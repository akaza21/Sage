use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_core::limits::LIMITS;
use sage_core::time::now_millis;
use sage_db::query::Query;

/// Non-session shell/global tables managed explicitly outside the derived session retarget pass.
/// Multi-chat relational tables (`chat_lineage`, `delegated_subthreads`) are explicitly fail-closed
/// guarded in `move_chat_in` before any mutation.
const NON_SESSION_TABLES: &[&str] = &[
    "acp_chat_project_moves",
    "acp_project_usage",
    "acp_store_usage",
    "app_state",
    "chat_lineage",
    "chat_session_heads",
    "chat_tabs",
    "chats",
    "delegated_subthreads",
    "delegation_requests",
    "delegation_root_counters",
    "delegation_wakes",
    "editor_buffers",
    "project_layouts",
    "project_roots",
    "projects",
    "resource_trash_intents",
    "schema_migrations",
    "thread_summary_counts",
    "workbench_tabs",
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OwnershipColumn {
    Turn,
    Session,
    Chat,
}

/// Discovers every schema table holding `project_id` together with a chat/session/turn key.
/// Fails closed if any unknown project-scoped table lacks a recognized ownership key.
fn discover_retarget_tables(
    transaction: &Transaction<'_>,
) -> AppResult<Vec<(String, OwnershipColumn)>> {
    let names: Vec<String> = transaction.values(
        "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        [],
    )?;

    let mut targets = Vec::new();
    for table in names {
        if NON_SESSION_TABLES.contains(&table.as_str()) {
            continue;
        }
        let cols: Vec<String> = transaction.values(
            &format!("SELECT name FROM pragma_table_info(\"{table}\")"),
            [],
        )?;
        let has = |name: &str| cols.iter().any(|c| c == name);
        if !has("project_id") {
            continue;
        }
        let ownership = if has("chat_id") {
            OwnershipColumn::Chat
        } else if has("session_id") {
            OwnershipColumn::Session
        } else if has("turn_id") {
            OwnershipColumn::Turn
        } else {
            return Err(AppError::Unsupported(format!(
                "Cannot move chat: unhandled project-scoped table '{table}'"
            )));
        };
        targets.push((table, ownership));
    }
    // Retarget turn- and session-keyed tables before chat-keyed tables so subselects against
    // `turns` and `agent_sessions` still observe the source `project_id`.
    targets.sort_by(|(la, oa), (lb, ob)| oa.cmp(ob).then_with(|| la.cmp(lb)));
    Ok(targets)
}

/// Moves an idle private chat's durable session history into `target`
/// inside the caller's transaction while keeping all SQLite immutability triggers intact.
///
/// Any live session head is cleared and non-terminal sessions/epochs transition cleanly to
/// closed/exited so the next turn launches inside the target project's working directory.
pub(super) fn move_in(
    transaction: &Transaction<'_>,
    [source, target, chat]: [&str; 3],
) -> AppResult<()> {
    let active_turn: bool = transaction.value(
            "SELECT EXISTS(
                SELECT 1 FROM turns
                WHERE project_id=?1 AND chat_id=?2
                  AND (terminal_at IS NULL OR state NOT IN ('completed','failed','cancelled','interrupted','deliveryUnknown'))
            )",
            [source, chat],
    )?;
    if active_turn {
        return refuse("Wait for the active turn to finish before moving this chat to a project");
    }

    let (sessions, turns, items, facts, bytes): (i64, i64, i64, i64, i64) = transaction.one(
        "SELECT
                (SELECT COUNT(*) FROM agent_sessions WHERE project_id=?1 AND chat_id=?2),
                COALESCE(SUM(turn_count), 0),
                COALESCE(SUM(item_count), 0),
                COALESCE(SUM(fact_count), 0),
                COALESCE(SUM(payload_bytes), 0)
             FROM acp_session_usage
             WHERE project_id=?1 AND chat_id=?2",
        params![source, chat],
        |row| row.try_into(),
    )?;

    let target_usage: Option<(i64, i64)> = transaction.maybe(
        "SELECT session_count, turn_count FROM acp_project_usage WHERE project_id=?1",
        [target],
        |row| row.try_into(),
    )?;
    if let Some((cur_sessions, cur_turns)) = target_usage {
        let max_sessions = LIMITS.durable.sessions_per_project;
        if cur_sessions + sessions > max_sessions as i64 {
            return Err(AppError::ResourceLimit(format!(
                "Target Project has reached its {max_sessions}-session limit"
            )));
        }
        let max_turns = LIMITS.durable.turns_per_project;
        if cur_turns + turns > max_turns as i64 {
            return Err(AppError::ResourceLimit(format!(
                "Target Project has reached its {max_turns}-turn limit"
            )));
        }
        transaction.run(
            "UPDATE acp_project_usage
                 SET session_count = session_count + ?2,
                     turn_count = turn_count + ?3,
                     item_count = item_count + ?4,
                     fact_count = fact_count + ?5,
                     payload_bytes = payload_bytes + ?6,
                     revision = revision + 1
                 WHERE project_id=?1",
            params![target, sessions, turns, items, facts, bytes],
        )?;
    }
    transaction.run(
        "UPDATE acp_project_usage
             SET session_count = MAX(0, session_count - ?2),
                 turn_count = MAX(0, turn_count - ?3),
                 item_count = MAX(0, item_count - ?4),
                 fact_count = MAX(0, fact_count - ?5),
                 payload_bytes = MAX(0, payload_bytes - ?6),
                 revision = revision + 1
             WHERE project_id=?1",
        params![source, sessions, turns, items, facts, bytes],
    )?;

    let now = now_millis();
    transaction.run(
        "DELETE FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
        params![source, chat],
    )?;
    // Step through valid state-machine transitions so immutability/transition triggers stay intact.
    transaction.run(
        "UPDATE session_runtime_epochs
             SET state='terminating'
             WHERE project_id=?1 AND chat_id=?2 AND state IN ('starting','running')",
        params![source, chat],
    )?;
    transaction.run(
        "UPDATE session_runtime_epochs
             SET state='exited', terminal_at=COALESCE(terminal_at, ?3)
             WHERE project_id=?1 AND chat_id=?2 AND state='terminating'",
        params![source, chat, now],
    )?;
    transaction.run(
        "UPDATE agent_sessions
             SET state='closing', residency='cold', updated_at=?3
             WHERE project_id=?1 AND chat_id=?2
               AND state IN ('created','starting','ready','active','recovering')",
        params![source, chat, now],
    )?;
    transaction.run(
        "UPDATE agent_sessions
             SET state='closed', residency='cold',
                 terminal_at=COALESCE(terminal_at, ?3), updated_at=?3
             WHERE project_id=?1 AND chat_id=?2 AND state='closing'",
        params![source, chat, now],
    )?;

    let tables = discover_retarget_tables(transaction)?;
    for (table, ownership) in tables {
        let owned = match ownership {
            OwnershipColumn::Chat => "chat_id=?3",
            OwnershipColumn::Session => {
                "session_id IN (SELECT id FROM agent_sessions WHERE project_id=?1 AND chat_id=?3)"
            }
            OwnershipColumn::Turn => {
                "turn_id IN (SELECT id FROM turns WHERE project_id=?1 AND chat_id=?3)"
            }
        };
        transaction.run(
            &format!("UPDATE \"{table}\" SET project_id=?2 WHERE project_id=?1 AND {owned}"),
            [source, target, chat],
        )?;
    }
    Ok(())
}
