use rusqlite::{Connection, params};
use sage_acp_store::MAX_RESTORED_TABS;
use sage_core::error::{AppError, AppResult};
use sage_core::limits::LIMITS;
use sage_db::query::Query;
use sage_domain::chat::ArchivedChatSummary;

const MAX_CHAT_ID_BYTES: usize = 512;

pub fn validate_chat_identifier(label: &str, value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_CHAT_ID_BYTES || value.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!(
            "{label} is not a valid bounded Chat identifier"
        )));
    }
    Ok(())
}

pub(crate) fn archived_chats_in(
    connection: &Connection,
    project_id: &str,
) -> AppResult<Vec<ArchivedChatSummary>> {
    connection.rows(
        "SELECT c.id,c.title
         FROM chats c
         WHERE c.project_id=?1
           AND c.id NOT IN (SELECT id FROM workbench_tabs
            WHERE json_extract(metadata_json,'$.ephemeral')=1)
           AND NOT EXISTS(
             SELECT 1 FROM chat_tabs a
             WHERE a.project_id=c.project_id AND a.chat_id=c.id
           )
         ORDER BY c.ordinal,c.id
         LIMIT ?2",
        params![project_id, LIMITS.durable.chats_per_project as i64],
        |row| {
            Ok(ArchivedChatSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                other_chats: 0,
            })
        },
    )
}

pub(crate) fn require_tab_room(open_tabs: usize) -> AppResult<()> {
    if open_tabs >= MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "This project is full. It can hold {MAX_RESTORED_TABS} chats and open files. \
             Archive a thread or close a file you no longer need, then try again."
        )));
    }
    Ok(())
}

pub(crate) fn require_stored_tab_room(connection: &Connection, project_id: &str) -> AppResult<()> {
    let open_tabs: i64 = connection.one(
        "SELECT COUNT(*) FROM workbench_tabs WHERE project_id=?1",
        [project_id],
        |row| row.get(0),
    )?;
    require_tab_room(open_tabs as usize)
}

pub(crate) fn next_tab_position(connection: &Connection, project_id: &str) -> AppResult<i64> {
    connection.one(
        "SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?1",
        [project_id],
        |row| row.get(0),
    )
}

pub(crate) fn first_chat_tab(
    connection: &Connection,
    project_id: &str,
) -> AppResult<Option<String>> {
    connection.maybe(
        "SELECT id FROM workbench_tabs WHERE project_id=?1 AND kind='chat'
         ORDER BY position, id LIMIT 1",
        [project_id],
        |row| row.get(0),
    )
}

pub(crate) fn show_chat_tab(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    now: i64,
) -> AppResult<usize> {
    connection.run(
        "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3 WHERE project_id=?1",
        params![project_id, chat_id, now],
    )
}

pub(crate) fn chat_is_attached(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<bool> {
    connection.one(
        "SELECT EXISTS(SELECT 1 FROM chat_tabs WHERE project_id=?1 AND chat_id=?2)",
        [project_id, chat_id],
        |row| row.get(0),
    )
}

pub(crate) fn chat_title(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    missing: &str,
) -> AppResult<String> {
    connection
        .maybe(
            "SELECT title FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )?
        .ok_or_else(|| AppError::InvalidRequest(missing.into()))
}

pub(crate) fn attach_chat_tab_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    attached_at: i64,
) -> AppResult<()> {
    transaction.run(
        "INSERT OR IGNORE INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
         VALUES (?1,?2,?2,?3)",
        params![project_id, chat_id, attached_at],
    )?;
    let attached: bool = transaction.one(
        "SELECT EXISTS(
           SELECT 1 FROM chat_tabs
           WHERE project_id=?1 AND chat_id=?2 AND tab_id=?2
         )",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    if !attached {
        return Err(AppError::InvalidRequest(
            "Chat tab identity conflicts with another attachment".into(),
        ));
    }
    Ok(())
}
