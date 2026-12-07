use rusqlite::{OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::{database::Database, error::SqliteResultExt};

pub fn chat_exists(database: &Database, project_id: &str, chat_id: &str) -> AppResult<bool> {
    database
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id = ?1 AND id = ?2)",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()
}

pub fn missing_chat_ids(database: &Database, chat_ids: Vec<String>) -> AppResult<Vec<String>> {
    let connection = database.connection();
    let mut missing = Vec::new();
    for chat in chat_ids {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chats WHERE id=?1)",
                [&chat],
                |row| row.get(0),
            )
            .db()?;
        if !exists {
            missing.push(chat);
        }
    }
    Ok(missing)
}

pub fn project_exists(database: &Database, project_id: &str) -> AppResult<bool> {
    database
        .read_connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [project_id],
            |row| row.get(0),
        )
        .db()
}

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

pub fn project_root_ids(database: &Database, project_id: &str) -> AppResult<Vec<String>> {
    let connection = database.connection();
    let mut statement = connection
        .prepare("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY ordinal,id LIMIT 9")
        .db()?;
    statement
        .query_map([project_id], |row| row.get::<_, String>(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()
}

pub fn app_preview_session_admitted(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    runtime_epoch: u64,
) -> AppResult<bool> {
    database
        .connection()
        .query_row(
            "SELECT EXISTS(
               SELECT 1
                 FROM app_state a
                 JOIN agent_sessions s
                   ON s.project_id=a.active_project_id
                 JOIN session_runtime_epochs e
                   ON e.project_id=s.project_id
                  AND e.chat_id=s.chat_id
                  AND e.session_id=s.id
                WHERE a.singleton=1
                  AND a.active_project_id=?1
                  AND s.project_id=?1
                  AND s.chat_id=?2
                  AND s.id=?3
                  AND s.state IN ('ready','active')
                  AND s.residency='hot'
                  AND e.runtime_epoch=?4
                  AND e.state='running'
            )",
            params![project_id, chat_id, session_id, runtime_epoch as i64],
            |row| row.get(0),
        )
        .db()
}

pub fn session_label_fields(
    database: &Database,
    session_id: &str,
) -> AppResult<Option<(String, String, String)>> {
    database
        .connection()
        .query_row(
            "SELECT projects.name, chats.title, agent_sessions.binding_id
             FROM agent_sessions
             JOIN chats ON chats.id=agent_sessions.chat_id
             JOIN projects ON projects.id=agent_sessions.project_id
             WHERE agent_sessions.id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .db()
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

pub fn chat_tab_attached_at(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Option<i64>> {
    database
        .connection()
        .query_row(
            "SELECT attached_at FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()
}
