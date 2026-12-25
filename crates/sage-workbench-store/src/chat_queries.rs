use rusqlite::{OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::{database::Database, error::SqliteResultExt};

macro_rules! chat_latest_turn {
    ($column:literal) => {
        concat!(
            "(SELECT t.",
            $column,
            " FROM turns t
           WHERE t.session_id = (SELECT s.id FROM agent_sessions s
             WHERE s.project_id = c.project_id AND s.chat_id = c.id
               AND EXISTS(SELECT 1 FROM turns present WHERE present.session_id = s.id AND ",
            sage_acp_store::visible_turn!("present.session_id", "present.id"),
            ")
             ORDER BY s.ordinal DESC, s.id DESC LIMIT 1) AND ",
            sage_acp_store::visible_turn!("t.session_id", "t.id"),
            "
           ORDER BY t.ordinal DESC, t.id DESC LIMIT 1)"
        )
    };
}

pub(crate) const CHAT_FINISHED_AT: &str = chat_latest_turn!("terminal_at");

pub(crate) const CHAT_LAST_BINDING_ID: &str = "(SELECT s.binding_id FROM agent_sessions s \
     WHERE s.project_id = c.project_id AND s.chat_id = c.id \
     ORDER BY s.ordinal DESC, s.id DESC LIMIT 1)";

pub fn chat_tab_exists(database: &Database, project_id: &str, chat_id: &str) -> AppResult<bool> {
    Ok(database
        .connection()
        .query_row(
            "SELECT 1 FROM chat_tabs WHERE project_id=?1 AND chat_id=?2 LIMIT 1",
            [project_id, chat_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .db()?
        .is_some())
}

pub fn chat_is_live_in_active_project(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> bool {
    database
        .connection()
        .query_row(
            "SELECT EXISTS(
               SELECT 1 FROM chat_tabs t
               JOIN projects p ON p.id=t.project_id
               JOIN app_state a ON a.singleton=1 AND a.active_project_id=t.project_id
               WHERE t.project_id=?1 AND t.chat_id=?2
             )",
            params![project_id, chat_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false)
}

/// Returns distinct chat IDs that currently have a non-terminal turn across all projects
/// (including inactive projects and private chats), bounded to 128 entries.
pub fn active_turn_chat_ids(database: &Database) -> AppResult<Vec<String>> {
    let connection = database.read_connection();
    let mut statement = connection
        .prepare(
            "SELECT DISTINCT chat_id
               FROM turns
              WHERE terminal_at IS NULL
                AND state NOT IN ('completed','cancelled','failed','interrupted','deliveryUnknown')
              LIMIT 128",
        )
        .db()?;
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()
}
