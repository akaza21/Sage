use rusqlite::{OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_domain::chat::ArchivedChatSummary;

const MAX_CHAT_ID_BYTES: usize = 512;
pub(crate) const MAX_ARCHIVED_CHATS: usize = 64;
const MAX_ARCHIVED_CHAT_BYTES: usize = MAX_ARCHIVED_CHATS * (512 + 1024);

pub fn validate_chat_identifier(label: &str, value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_CHAT_ID_BYTES || value.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!(
            "{label} is not a valid bounded Chat identifier"
        )));
    }
    Ok(())
}

pub(crate) fn archived_chats_in(
    connection: &rusqlite::Connection,
    project_id: &str,
) -> AppResult<Vec<ArchivedChatSummary>> {
    let mut statement = connection.prepare(
        "SELECT c.id,c.title
         FROM chats c
         WHERE c.project_id=?1
           AND c.id NOT IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1)
           AND NOT EXISTS(
             SELECT 1 FROM chat_tabs a
             WHERE a.project_id=c.project_id AND a.chat_id=c.id
           )
         ORDER BY c.ordinal,c.id
         LIMIT ?2",
    ).db()?;
    let rows = statement
        .query_map(params![project_id, MAX_ARCHIVED_CHATS as i64 + 1], |row| {
            Ok(ArchivedChatSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                other_chats: 0,
            })
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if rows.len() > MAX_ARCHIVED_CHATS {
        return Err(AppError::ResourceLimit(format!(
            "Project exceeds its {MAX_ARCHIVED_CHATS}-archived-Chat limit"
        )));
    }
    let mut bytes = 0_usize;
    for chat in &rows {
        validate_chat_identifier("Archived Chat ID", &chat.id)?;
        if chat.title.is_empty() || chat.title.len() > 1024 {
            return Err(AppError::InvalidRequest(
                "archived Chat title is invalid".into(),
            ));
        }
        bytes = bytes
            .checked_add(chat.id.len())
            .and_then(|value| value.checked_add(chat.title.len()))
            .ok_or_else(|| AppError::ResourceLimit("archived Chat metadata overflow".into()))?;
    }
    if bytes > MAX_ARCHIVED_CHAT_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "archived Chat metadata exceeds its {MAX_ARCHIVED_CHAT_BYTES}-byte limit"
        )));
    }
    Ok(rows)
}

pub(crate) fn durable_chat_title_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> AppResult<String> {
    transaction
        .query_row(
            "SELECT title FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .ok_or_else(|| {
            AppError::InvalidRequest("Chat tab does not reference an existing durable Chat".into())
        })
}

pub(crate) fn attach_chat_tab_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    attached_at: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT OR IGNORE INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
         VALUES (?1,?2,?2,?3)",
            params![project_id, chat_id, attached_at],
        )
        .db()?;
    let attached: bool = transaction
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM chat_tabs
           WHERE project_id=?1 AND chat_id=?2 AND tab_id=?2
         )",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    if !attached {
        return Err(AppError::InvalidRequest(
            "Chat tab identity conflicts with another attachment".into(),
        ));
    }
    Ok(())
}
