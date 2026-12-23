use sage_acp_protocol::contract::{SageChatId, SageServerRequestId};
use sage_core::limits::LIMITS;
use sage_db::database::Database;

use super::{
    StoreError, history_items, item_rows, projection_decode::decode_item, terminalize::OPEN_TURNS,
};
use crate::projection::ItemProjection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub item: ItemProjection,
    pub request_id: SageServerRequestId,
    pub thread_chat_id: SageChatId,
    pub thread_title: String,
    pub binding_id: String,
}

pub fn load_open_requests(database: &Database) -> Result<Vec<OpenRequest>, StoreError> {
    let connection = database.read_connection();
    let mut statement = connection.prepare(&format!(
        "SELECT {},r.id,r.state,r.normalized_payload_json,r.kind,
                COALESCE(d.root_chat_id,r.chat_id),c.title,s.binding_id
         FROM (SELECT project_id,chat_id,session_id,id,runtime_epoch FROM turns WHERE {}) t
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
         WHERE r.kind='permission' AND r.state IN ('received','asked')
         ORDER BY r.created_at,r.id LIMIT {}",
        item_rows::item_columns_sql(Some("i")),
        OPEN_TURNS,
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
    let item = item_rows::item_row_from_sql(row)?;
    let permission = history_items::permission(row, &item)?;
    Ok(OpenRequest {
        item: decode_item(item, permission, &[])?,
        request_id: SageServerRequestId::parse(row.get::<_, String>(20)?)
            .map_err(|_| StoreError::Corrupt("server request id"))?,
        thread_chat_id: SageChatId::parse(row.get::<_, String>(24)?)
            .map_err(|_| StoreError::Corrupt("thread chat id"))?,
        thread_title: row.get(25)?,
        binding_id: row.get(26)?,
    })
}
