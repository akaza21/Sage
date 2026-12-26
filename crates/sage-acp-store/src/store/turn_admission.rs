//! What a Turn must pass before it opens, whoever opens it: a user prompt
//! (`PrepareTurn`) or the harness itself (`OpenHarnessTurn`). Each check
//! runs inside the opening transaction on the store writer.

use rusqlite::{Connection, Transaction};

use super::{StoreError, facts::owner_params, rows::Rows};
use sage_acp_protocol::scheduler::RuntimeOwner;

/// The session's head runs `runtime_epoch`, is resident, and holds no Turn
/// the user undid, so a Turn may open on it.
pub(super) fn require_current_runtime(
    transaction: &Transaction<'_>,
    owner: &RuntimeOwner,
) -> Result<(), StoreError> {
    let runtime: Option<(String, String)> = transaction.maybe(
        "SELECT s.state,s.residency FROM agent_sessions s
         JOIN chat_session_heads h ON h.session_id=s.id
         JOIN session_runtime_epochs e ON e.session_id=s.id AND e.state='running'
         WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3 AND e.runtime_epoch=?4",
        owner_params![owner],
    )?;
    match runtime {
        Some((state, residency))
            if matches!(state.as_str(), "ready" | "active") && residency == "hot" => {}
        _ => {
            return Err(StoreError::Conflict("sessionEpoch"));
        }
    }
    // A runtime still holding a Turn the user undid is as stale as an
    // earlier epoch: its next Turn would answer with the undone Turn in
    // context. The undo's record and this check commit in SQLite's write
    // order, so a Turn either opens before the undo is recorded (which then
    // refuses it) or is refused here.
    match super::turn_undo::pending_thread_rewind(transaction, owner.session_id.as_str())? {
        Some(rewind) if rewind.held_by(owner.runtime_epoch) => {
            Err(StoreError::Conflict("sessionEpoch"))
        }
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
    let ordinal = transaction.one(
        "SELECT COALESCE(MAX(ordinal), -1) + 1 FROM turns WHERE session_id=?1",
        [session],
    )?;
    if ordinal < 0 {
        return Err(StoreError::CounterExhausted);
    }
    Ok(ordinal)
}

/// An open Turn of a running epoch, on the binding when one is named.
pub(super) fn turn_is_live(
    connection: &Connection,
    owner: &RuntimeOwner,
    turn: &str,
    binding_digest: Option<&str>,
) -> rusqlite::Result<bool> {
    connection.one(
        "SELECT EXISTS(SELECT 1 FROM turns t
         JOIN agent_sessions s ON s.id=t.session_id
         JOIN session_runtime_epochs e ON e.session_id=t.session_id
           AND e.runtime_epoch=t.runtime_epoch
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.session_id=?3 AND t.runtime_epoch=?4
           AND t.id=?5 AND (?6 IS NULL OR s.binding_digest=?6)
           AND s.state IN ('ready','active') AND e.state='running' AND t.state NOT IN (
             'completed','interrupted','cancelled','failed','deliveryUnknown'
           ))",
        owner_params![owner, turn, binding_digest],
    )
}
