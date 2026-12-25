use rusqlite::params;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_core::text::clip_utf8;
use sage_db::database::Database;

use super::history::load_project_roots;
use super::projection_decode::decode_item;
use super::threads::prompt_text;
use super::{StoreError, item_rows, turn_undo};
use crate::projection::ItemProjection;

const MAX_SENT_MESSAGES: i64 = 2_000;
const MAX_MESSAGE_BYTES: usize = 1_024;

/// One message the user sent in a Chat, with the start of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMessage {
    pub item_id: String,
    pub turn_id: String,
    pub text: String,
    pub sent_at: i64,
    pub was_cut_short: bool,
}

impl SentMessage {
    /// Nothing when the item is not a message of the user, or has no words.
    pub fn from_item(item: &ItemProjection, was_cut_short: bool) -> Option<Self> {
        let (own_text, files) = sage_acp_core::split_attached_files(prompt_text(item)?);
        let text = if own_text.trim().is_empty() {
            files.join(", ")
        } else {
            own_text
        };
        Some(Self {
            item_id: item.id.as_str().to_owned(),
            turn_id: item.turn_id.as_str().to_owned(),
            text: clip_utf8(text.trim(), MAX_MESSAGE_BYTES).to_owned(),
            sent_at: item.created_at,
            was_cut_short,
        })
    }
}

/// The newest messages the user sent in a Chat, oldest first, without the ones
/// they undid.
pub fn load_sent_messages(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<Vec<SentMessage>, StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project_id)?;
    let columns = item_rows::item_columns_sql(Some("i"));
    let is_visible = turn_undo::visible_turn!("i.session_id", "i.turn_id");
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {columns},t.state IN ('failed','cancelled','interrupted') AS was_cut_short
         FROM items i JOIN turns t ON t.id=i.turn_id
         JOIN agent_sessions s ON s.id=i.session_id
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary' AND i.kind='text'
           AND (json_extract(i.payload_json,'$.kind')='userPrompt'
             OR json_extract(i.payload_json,'$.payload.role')='user') AND {is_visible}
         ORDER BY s.ordinal DESC,t.ordinal DESC,i.ordinal DESC LIMIT ?3"
    ))?;
    let mut rows = statement.query(params![
        project_id.as_str(),
        chat_id.as_str(),
        MAX_SENT_MESSAGES
    ])?;
    let mut messages = Vec::new();
    while let Some(row) = rows.next()? {
        let was_cut_short = row.get("was_cut_short")?;
        match decode_item(item_rows::item_row_from_sql(row)?, None, &roots) {
            Ok(item) => messages.extend(SentMessage::from_item(&item, was_cut_short)),
            Err(error) => tracing::debug!(%error, "skipped an unreadable message"),
        }
    }
    messages.reverse();
    Ok(messages)
}
