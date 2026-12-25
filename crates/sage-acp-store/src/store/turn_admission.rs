//! What a Turn must pass before it opens, whoever opens it: a user prompt
//! (`PrepareTurn`) or the harness itself (`OpenHarnessTurn`). Each check
//! runs inside the opening transaction on the store writer.

use rusqlite::{OptionalExtension, Transaction, params};

use super::StoreError;

/// The session's head runs `runtime_epoch`, is resident, and holds no Turn
/// the user undid, so a Turn may open on it.
pub(super) fn require_current_runtime(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
) -> Result<(), StoreError> {
    let owner: Option<(String, String)> = transaction
        .query_row(
            "SELECT s.state,s.residency FROM agent_sessions s
         JOIN chat_session_heads h ON h.session_id=s.id
         JOIN session_runtime_epochs e ON e.session_id=s.id AND e.state='running'
         WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3 AND e.runtime_epoch=?4",
            params![project_id, chat_id, session_id, runtime_epoch.get() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match owner {
        Some((state, residency))
            if matches!(state.as_str(), "ready" | "active") && residency == "hot" => {}
        _ => {
            return Err(StoreError::Conflict {
                resource: "sessionEpoch",
            });
        }
    }
    // A runtime still holding a Turn the user undid is as stale as an
    // earlier epoch: its next Turn would answer with the undone Turn in
    // context. The undo's record and this check commit in SQLite's write
    // order, so a Turn either opens before the undo is recorded (which then
    // refuses it) or is refused here.
    match super::turn_undo::pending_thread_rewind(transaction, session_id)? {
        Some(rewind) if rewind.held_by(runtime_epoch) => Err(StoreError::Conflict {
            resource: "sessionEpoch",
        }),
        _ => Ok(()),
    }
}

/// A Turn never opens in a Project while Sage changes its repository's
/// working tree; the lease and this check share the store writer.
pub(super) fn ensure_repository_unleased(
    transaction: &Transaction<'_>,
    project_id: &str,
) -> Result<(), StoreError> {
    if let Some(pause) = super::repository_pause::project_pause(transaction, project_id)? {
        return Err(StoreError::RepositoryBusy(pause));
    }
    Ok(())
}

pub(super) fn next_turn_ordinal(
    transaction: &rusqlite::Transaction<'_>,
    session: &str,
) -> Result<i64, StoreError> {
    let ordinal = transaction.query_row(
        "SELECT COALESCE(MAX(ordinal), -1) + 1 FROM turns WHERE session_id=?1",
        [session],
        |row| row.get(0),
    )?;
    if ordinal < 0 {
        return Err(StoreError::CounterExhausted);
    }
    Ok(ordinal)
}
