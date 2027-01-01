use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::query::Query;

use sage_core::limits::LIMITS;

pub(super) fn move_in(
    transaction: &Transaction<'_>,
    [source, target, chat]: [&str; 3],
    turn: &str,
) -> AppResult<()> {
    let (session, bytes): (String, i64) = transaction.one(
        "SELECT t.session_id,u.payload_bytes FROM turns t
         JOIN acp_session_usage u ON u.session_id=t.session_id
         WHERE t.id=?1 AND t.project_id=?2 AND t.chat_id=?3",
        params![turn, source, chat],
        |row| row.try_into(),
    )?;
    let changed = transaction.run(
        "UPDATE acp_project_usage SET session_count=session_count+1,turn_count=turn_count+1,
         item_count=item_count+1,fact_count=fact_count+1,payload_bytes=payload_bytes+?2,
         revision=revision+1 WHERE project_id=?1 AND session_count<?3 AND turn_count<?4",
        params![
            target,
            bytes,
            LIMITS.durable.sessions_per_project as i64,
            LIMITS.durable.turns_per_project as i64
        ],
    )?;
    if changed != 1 {
        let usage: Option<(i64, i64)> = transaction.maybe(
            "SELECT session_count, turn_count FROM acp_project_usage WHERE project_id=?1",
            [target],
            |row| row.try_into(),
        )?;
        if let Some((sessions, _)) = usage
            && sessions >= LIMITS.durable.sessions_per_project as i64
        {
            return Err(AppError::ResourceLimit(format!(
                "Target Project has reached its {}-session limit",
                LIMITS.durable.sessions_per_project
            )));
        }
        return Err(AppError::ResourceLimit(format!(
            "Target Project has reached its {}-turn limit",
            LIMITS.durable.turns_per_project
        )));
    }
    transaction.run(
        "UPDATE acp_project_usage SET session_count=session_count-1,turn_count=turn_count-1,
         item_count=item_count-1,fact_count=fact_count-1,payload_bytes=payload_bytes-?2,
         revision=revision+1 WHERE project_id=?1",
        params![source, bytes],
    )?;
    transaction.run(
        "UPDATE agent_sessions SET project_id=?2 WHERE project_id=?1 AND chat_id=?3 AND id=?4",
        params![source, target, chat, session],
    )?;
    for table in [
        "session_runtime_epochs",
        "turns",
        "items",
        "session_facts",
        "acp_session_usage",
    ] {
        let changed = transaction.run(
            &format!(
                "UPDATE {table} SET project_id=?2
                        WHERE project_id=?1 AND chat_id=?3 AND session_id=?4"
            ),
            params![source, target, chat, session],
        )?;
        if changed != 1 {
            return refuse("Legacy welcome ownership is inconsistent");
        }
    }
    Ok(())
}
