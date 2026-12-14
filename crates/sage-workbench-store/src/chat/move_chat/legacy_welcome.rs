use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use sage_core::limits::LIMITS;
use sage_domain::chat::MoveChatRequest;

pub(super) fn move_in(
    transaction: &Transaction<'_>,
    request: &MoveChatRequest,
    turn: &str,
) -> AppResult<()> {
    let (session, bytes): (String, i64) = transaction
        .query_row(
            "SELECT t.session_id,u.payload_bytes FROM turns t
         JOIN acp_session_usage u ON u.session_id=t.session_id
         WHERE t.id=?1 AND t.project_id=?2 AND t.chat_id=?3",
            params![turn, request.project_id, request.chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .db()?;
    let changed = transaction
        .execute(
            "UPDATE acp_project_usage SET session_count=session_count+1,turn_count=turn_count+1,
         item_count=item_count+1,fact_count=fact_count+1,payload_bytes=payload_bytes+?2,
         revision=revision+1 WHERE project_id=?1 AND session_count<?3 AND turn_count<?4",
            params![
                request.target_project_id,
                bytes,
                LIMITS.durable.sessions_per_project as i64,
                LIMITS.durable.turns_per_project as i64
            ],
        )
        .db()?;
    if changed != 1 {
        return Err(AppError::ResourceLimit(
            "Target Project cannot admit legacy welcome history".into(),
        ));
    }
    transaction
        .execute(
            "UPDATE acp_project_usage SET session_count=session_count-1,turn_count=turn_count-1,
         item_count=item_count-1,fact_count=fact_count-1,payload_bytes=payload_bytes-?2,
         revision=revision+1 WHERE project_id=?1",
            params![request.project_id, bytes],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO acp_chat_project_moves(singleton, source_project_id, target_project_id, chat_id)
             VALUES(1, ?1, ?2, ?3)",
            params![request.project_id, request.target_project_id, request.chat_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE agent_sessions SET project_id=?2 WHERE project_id=?1 AND chat_id=?3 AND id=?4",
            params![
                request.project_id,
                request.target_project_id,
                request.chat_id,
                session
            ],
        )
        .db()?;
    for table in [
        "session_runtime_epochs",
        "turns",
        "items",
        "session_facts",
        "acp_session_usage",
    ] {
        let changed = transaction
            .execute(
                &format!(
                    "UPDATE {table} SET project_id=?2 WHERE project_id=?1 AND chat_id=?3 AND session_id=?4"
                ),
                params![
                    request.project_id,
                    request.target_project_id,
                    request.chat_id,
                    session
                ],
            )
            .db()?;
        if changed != 1 {
            return Err(AppError::InvalidRequest(
                "Legacy welcome ownership is inconsistent".into(),
            ));
        }
    }
    transaction
        .execute("DELETE FROM acp_chat_project_moves WHERE singleton = 1", [])
        .db()?;
    Ok(())
}
