use rusqlite::Connection;
use sage_acp_protocol::contract::{SageChatId, SageServerRequestId};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_core::limits::LIMITS;
use sage_db::database::Database;

use super::{
    StoreError,
    facts::parse,
    history_items, item_rows,
    projection_decode::{ItemRow, decode_item},
    rows::FromRow,
    terminalize::OPEN_TURNS,
    turn_undo::visible_turn,
};
use crate::projection::{ItemContent, ItemProjection};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub item: ItemProjection,
    pub request_id: SageServerRequestId,
    pub thread_chat_id: SageChatId,
    pub thread_title: String,
    pub binding_id: String,
}

/// A question that came with a message, so the agent went on without waiting. Only the end of the
/// turn cancels it, while the agent itself can take back any other request.
const ASKED_IN_MESSAGE: &str = "r.state='cancelled' AND EXISTS(
    SELECT 1 FROM items said WHERE said.turn_id=r.turn_id AND said.kind='text'
     AND 'string:'||said.external_item_id=r.external_request_id)";

impl OpenRequest {
    /// Whether the agent ended its turn without waiting for this answer, which then goes out as
    /// the next message.
    pub fn outlives_its_turn(&self) -> bool {
        self.item.is_question_left_open()
    }
}

impl ItemProjection {
    /// Whether this question was still unanswered when its turn ended.
    pub fn is_question_left_open(&self) -> bool {
        matches!(
            &self.content,
            ItemContent::PermissionRequest {
                state: ServerRequestState::Cancelled,
                user_input: Some(input),
                ..
            } if !input.is_confirmation()
                && input.url.is_none()
                && !input.questions.as_slice().iter().any(|question| question.secret)
        )
    }
}

/// The questions of the running turns, and those that the last answer of a chat ended with.
pub fn load_open_requests(database: &Database) -> Result<Vec<OpenRequest>, StoreError> {
    let connection = database.read_connection();
    let connection = connection.unchecked_transaction()?;
    let mut requests = read(
        &connection,
        &format!(
            "SELECT project_id,chat_id,session_id,id,runtime_epoch FROM turns WHERE {OPEN_TURNS}"
        ),
        "r.state IN ('received','asked')",
    )?;
    let ended = read(
        &connection,
        concat!(
            "SELECT t.project_id,t.chat_id,t.session_id,t.id,t.runtime_epoch
         FROM chat_tabs tab CROSS JOIN chat_session_heads h
           ON h.project_id=tab.project_id AND h.chat_id=tab.chat_id
         CROSS JOIN turns t ON t.session_id=h.session_id AND t.state='completed'
          AND t.ordinal=(SELECT MAX(ordinal) FROM turns WHERE session_id=h.session_id)
          AND ",
            visible_turn!("t.session_id", "t.id")
        ),
        ASKED_IN_MESSAGE,
    )?;
    requests.extend(ended.into_iter().filter(OpenRequest::outlives_its_turn));
    Ok(requests)
}

fn read(connection: &Connection, turns: &str, open: &str) -> Result<Vec<OpenRequest>, StoreError> {
    let mut statement = connection.prepare(&format!(
        "SELECT {},r.id,r.state,r.normalized_payload_json,r.kind,
                COALESCE(d.root_chat_id,r.chat_id),c.title,s.binding_id
         FROM ({turns}) t
         CROSS JOIN server_requests r
           ON r.project_id=t.project_id AND r.chat_id=t.chat_id AND r.session_id=t.session_id
          AND r.turn_id=t.id AND r.runtime_epoch=t.runtime_epoch
         CROSS JOIN items i ON i.turn_id=r.turn_id AND i.session_id=r.session_id
          AND i.runtime_epoch=r.runtime_epoch AND i.kind='permissionRequest'
          AND i.external_item_id=r.external_request_id
         LEFT JOIN delegated_subthreads d
           ON d.project_id=r.project_id AND d.child_chat_id=r.chat_id
         JOIN chats c ON c.id=COALESCE(d.root_chat_id,r.chat_id)
         JOIN agent_sessions s ON s.id=r.session_id
         WHERE r.kind='permission' AND {open}
         ORDER BY r.created_at,r.id LIMIT {}",
        item_rows::item_columns_sql("i"),
        LIMITS.queues.server_requests_global
    ))?;
    let mut rows = statement.query([])?;
    let mut requests = Vec::new();
    while let Some(row) = rows.next()? {
        match open_request(row) {
            Ok(request) => requests.push(request),
            Err(error) => tracing::warn!(%error, "skipped an unreadable open request"),
        }
    }
    Ok(requests)
}

fn open_request(row: &rusqlite::Row<'_>) -> Result<OpenRequest, StoreError> {
    let item = ItemRow::from_row(row)?;
    let permission = history_items::permission(row, &item)?;
    Ok(OpenRequest {
        item: decode_item(item, permission, &[])?,
        request_id: parse(
            row.get(20)?,
            SageServerRequestId::parse,
            "server request id",
        )?,
        thread_chat_id: parse(row.get(24)?, SageChatId::parse, "thread chat id")?,
        thread_title: row.get(25)?,
        binding_id: row.get(26)?,
    })
}
