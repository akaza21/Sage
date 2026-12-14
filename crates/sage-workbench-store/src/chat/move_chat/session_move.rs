use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_core::limits::LIMITS;
use sage_core::time::now_millis;
use sage_db::error::SqliteResultExt;
use sage_domain::chat::MoveChatRequest;

/// Non-session shell/global tables managed explicitly outside the derived session retarget pass.
const NON_SESSION_TABLES: &[&str] = &[
    "acp_chat_project_moves",
    "acp_project_usage",
    "acp_store_usage",
    "app_state",
    "chat_lineage",
    "chat_session_heads",
    "chat_tabs",
    "chats",
    "editor_buffers",
    "project_layouts",
    "project_roots",
    "projects",
    "resource_trash_intents",
    "schema_migrations",
    "workbench_tabs",
];

#[derive(Clone, Copy)]
enum OwnershipColumn {
    ChatId,
    SessionId,
    TurnId,
}

/// Discovers every schema table holding `project_id` together with a chat/session/turn key
/// so future durable tables are retargeted automatically without maintaining a hard-coded list.
fn discover_retarget_tables(
    transaction: &Transaction<'_>,
) -> AppResult<Vec<(String, OwnershipColumn)>> {
    let mut stmt = transaction
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .db()?;
    let names: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;

    let mut targets = Vec::new();
    for table in names {
        if NON_SESSION_TABLES.contains(&table.as_str()) {
            continue;
        }
        let mut col_stmt = transaction
            .prepare(&format!("SELECT name FROM pragma_table_info(\"{table}\")"))
            .db()?;
        let cols: Vec<String> = col_stmt
            .query_map([], |row| row.get(0))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        let has = |name: &str| cols.iter().any(|c| c == name);
        if !has("project_id") {
            continue;
        }
        let key = if has("chat_id") {
            Some(OwnershipColumn::ChatId)
        } else if has("session_id") {
            Some(OwnershipColumn::SessionId)
        } else if has("turn_id") {
            Some(OwnershipColumn::TurnId)
        } else {
            None
        };
        if let Some(ownership) = key {
            targets.push((table, ownership));
        }
    }
    Ok(targets)
}

/// Moves an idle private chat's durable session history into `request.target_project_id`
/// inside the caller's transaction while keeping all SQLite immutability triggers intact.
///
/// Any live session head is cleared and non-terminal sessions/epochs transition cleanly to
/// closed/exited so the next turn launches inside the target project's working directory.
pub(super) fn move_in(transaction: &Transaction<'_>, request: &MoveChatRequest) -> AppResult<()> {
    let active_turn: bool = transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM turns
                WHERE project_id=?1 AND chat_id=?2
                  AND (terminal_at IS NULL OR state NOT IN ('completed','failed','cancelled','interrupted','deliveryUnknown'))
            )",
            params![request.project_id, request.chat_id],
            |row| row.get(0),
        )
        .db()?;
    if active_turn {
        return Err(AppError::InvalidRequest(
            "Wait for the active turn to finish before moving this chat to a project".into(),
        ));
    }

    let (sessions, turns, items, facts, bytes): (i64, i64, i64, i64, i64) = transaction
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM agent_sessions WHERE project_id=?1 AND chat_id=?2),
                COALESCE(SUM(turn_count), 0),
                COALESCE(SUM(item_count), 0),
                COALESCE(SUM(fact_count), 0),
                COALESCE(SUM(payload_bytes), 0)
             FROM acp_session_usage
             WHERE project_id=?1 AND chat_id=?2",
            params![request.project_id, request.chat_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .db()?;

    let target_usage: Option<(i64, i64)> = transaction
        .query_row(
            "SELECT session_count, turn_count FROM acp_project_usage WHERE project_id=?1",
            [&request.target_project_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?;
    if let Some((cur_sessions, cur_turns)) = target_usage {
        if cur_sessions + sessions > LIMITS.durable.sessions_per_project as i64
            || cur_turns + turns > LIMITS.durable.turns_per_project as i64
        {
            return Err(AppError::ResourceLimit(
                "Target Project has reached its session or turn limit".into(),
            ));
        }
        transaction
            .execute(
                "UPDATE acp_project_usage
                 SET session_count = session_count + ?2,
                     turn_count = turn_count + ?3,
                     item_count = item_count + ?4,
                     fact_count = fact_count + ?5,
                     payload_bytes = payload_bytes + ?6,
                     revision = revision + 1
                 WHERE project_id=?1",
                params![
                    request.target_project_id,
                    sessions,
                    turns,
                    items,
                    facts,
                    bytes
                ],
            )
            .db()?;
    }
    transaction
        .execute(
            "UPDATE acp_project_usage
             SET session_count = MAX(0, session_count - ?2),
                 turn_count = MAX(0, turn_count - ?3),
                 item_count = MAX(0, item_count - ?4),
                 fact_count = MAX(0, fact_count - ?5),
                 payload_bytes = MAX(0, payload_bytes - ?6),
                 revision = revision + 1
             WHERE project_id=?1",
            params![request.project_id, sessions, turns, items, facts, bytes],
        )
        .db()?;

    let now = now_millis();
    transaction
        .execute(
            "DELETE FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
            params![request.project_id, request.chat_id],
        )
        .db()?;
    // Step through valid state-machine transitions so immutability/transition triggers stay intact.
    transaction
        .execute(
            "UPDATE session_runtime_epochs
             SET state='terminating'
             WHERE project_id=?1 AND chat_id=?2 AND state IN ('starting','running')",
            params![request.project_id, request.chat_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE session_runtime_epochs
             SET state='exited', terminal_at=COALESCE(terminal_at, ?3)
             WHERE project_id=?1 AND chat_id=?2 AND state='terminating'",
            params![request.project_id, request.chat_id, now],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE agent_sessions
             SET state='closing', residency='cold', updated_at=?3
             WHERE project_id=?1 AND chat_id=?2
               AND state IN ('created','starting','ready','active','recovering')",
            params![request.project_id, request.chat_id, now],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE agent_sessions
             SET state='closed', residency='cold',
                 terminal_at=COALESCE(terminal_at, ?3), updated_at=?3
             WHERE project_id=?1 AND chat_id=?2 AND state='closing'",
            params![request.project_id, request.chat_id, now],
        )
        .db()?;

    let tables = discover_retarget_tables(transaction)?;
    transaction
        .execute(
            "INSERT INTO acp_chat_project_moves(singleton, source_project_id, target_project_id, chat_id)
             VALUES(1, ?1, ?2, ?3)",
            params![request.project_id, request.target_project_id, request.chat_id],
        )
        .db()?;
    for (table, ownership) in tables {
        let sql = match ownership {
            OwnershipColumn::ChatId => {
                format!("UPDATE \"{table}\" SET project_id=?2 WHERE project_id=?1 AND chat_id=?3")
            }
            OwnershipColumn::SessionId => format!(
                "UPDATE \"{table}\" SET project_id=?2
                 WHERE project_id=?1
                   AND session_id IN (SELECT id FROM agent_sessions WHERE chat_id=?3)"
            ),
            OwnershipColumn::TurnId => format!(
                "UPDATE \"{table}\" SET project_id=?2
                 WHERE project_id=?1
                   AND turn_id IN (SELECT id FROM turns WHERE chat_id=?3)"
            ),
        };
        transaction
            .execute(
                &sql,
                params![
                    request.project_id,
                    request.target_project_id,
                    request.chat_id
                ],
            )
            .db()?;
    }
    transaction
        .execute("DELETE FROM acp_chat_project_moves WHERE singleton = 1", [])
        .db()?;
    Ok(())
}
