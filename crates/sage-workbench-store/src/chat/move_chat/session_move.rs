use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_core::limits::LIMITS;
use sage_core::time::now_millis;
use sage_db::error::SqliteResultExt;
use sage_domain::chat::MoveChatRequest;

const SESSION_SCOPED_TABLES: &[&str] = &[
    "agent_sessions",
    "session_runtime_epochs",
    "turns",
    "session_activities",
    "items",
    "server_requests",
    "session_facts",
    "acp_session_usage",
    "acp_file_change_snapshots",
    "acp_turn_usage_snapshots",
    "acp_turn_terminal_reasons",
    "chat_queued_prompts",
    "chat_image_artifacts",
    "acp_child_thread_owners",
    "acp_child_thread_bindings",
    "acp_child_thread_transcripts",
    "acp_turn_workspace_changes",
    "acp_session_surfaces",
    "acp_child_thread_states",
    "delegated_subthreads",
];

const GUARDED_TRIGGER_TABLES: &[&str] = &[
    "agent_sessions",
    "session_runtime_epochs",
    "turns",
    "session_activities",
    "items",
    "server_requests",
    "session_facts",
    "acp_file_change_snapshots",
    "chat_session_heads",
];

/// Moves an idle private chat's durable session history into `request.target_project_id`.
///
/// Any live session head is cleared and non-terminal sessions are closed so the next turn
/// launches cleanly inside the target project's working directory.
pub(super) fn move_in(transaction: &Transaction<'_>, request: &MoveChatRequest) -> AppResult<()> {
    let active_turn: bool = transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM turns
                WHERE project_id=?1 AND chat_id=?2
                  AND (terminal_at IS NULL OR state NOT IN ('completed','failed','cancelled'))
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

    let mut guards: Vec<(String, String)> = Vec::new();
    for tbl in GUARDED_TRIGGER_TABLES {
        let mut stmt = transaction
            .prepare(
                "SELECT name, sql FROM sqlite_schema
                 WHERE type='trigger' AND tbl_name=?1 AND sql IS NOT NULL
                   AND sql LIKE '%BEFORE UPDATE%'",
            )
            .db()?;
        let rows = stmt
            .query_map([tbl], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .db()?;
        for row in rows {
            guards.push(row.db()?);
        }
    }
    for (name, _) in &guards {
        transaction
            .execute_batch(&format!("DROP TRIGGER {name}"))
            .db()?;
    }

    let now = now_millis();
    transaction
        .execute(
            "DELETE FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
            params![request.project_id, request.chat_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE agent_sessions
             SET state='closed', residency='cold',
                 terminal_at=COALESCE(terminal_at, ?3), updated_at=?3
             WHERE project_id=?1 AND chat_id=?2
               AND state NOT IN ('closed','failed','incompatible')",
            params![request.project_id, request.chat_id, now],
        )
        .db()?;

    for table in SESSION_SCOPED_TABLES {
        let has_col = |col: &str| -> AppResult<bool> {
            transaction
                .query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name=?1)"
                    ),
                    [col],
                    |row| row.get(0),
                )
                .db()
        };
        if !has_col("project_id")? {
            continue;
        }
        if has_col("chat_id")? {
            transaction
                .execute(
                    &format!("UPDATE {table} SET project_id=?2 WHERE project_id=?1 AND chat_id=?3"),
                    params![
                        request.project_id,
                        request.target_project_id,
                        request.chat_id
                    ],
                )
                .db()?;
        } else if has_col("session_id")? {
            transaction
                .execute(
                    &format!(
                        "UPDATE {table} SET project_id=?2
                         WHERE project_id=?1
                           AND session_id IN (SELECT id FROM agent_sessions WHERE project_id=?2 AND chat_id=?3)"
                    ),
                    params![
                        request.project_id,
                        request.target_project_id,
                        request.chat_id
                    ],
                )
                .db()?;
        } else if has_col("turn_id")? {
            transaction
                .execute(
                    &format!(
                        "UPDATE {table} SET project_id=?2
                         WHERE project_id=?1
                           AND turn_id IN (SELECT id FROM turns WHERE project_id=?2 AND chat_id=?3)"
                    ),
                    params![
                        request.project_id,
                        request.target_project_id,
                        request.chat_id
                    ],
                )
                .db()?;
        }
    }

    for (_, sql) in guards {
        transaction.execute_batch(&sql).db()?;
    }
    Ok(())
}
