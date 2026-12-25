//! Reconcile undo plans only across a proven zero-process boundary.
//!
//! An intent proves preparation, not dispatch or completion. Claude's
//! `rewind_files` acknowledges completion only in its live control response;
//! the binding has no durable receipt or verified replay contract. Restores
//! can be partial (including skipped paths), so neither exit nor a repeated
//! request proves all files were restored. Roll back an unsettled intent:
//! keep the turn visible and its transcript uncut, and retire the uncertain
//! session rather than resuming it or claiming a completed workspace restore.
//! SDK contract: https://code.claude.com/docs/en/agent-sdk/typescript#rewindfilesresult
use super::*;

// Keep the affinity-free receipt comparison used by intent::PENDING_SQL.
pub const RECOVER_PARKED_SQL: &str = "SELECT f.project_id,f.chat_id FROM session_facts f
     WHERE f.kind='turnUndoStarted'
       AND NOT EXISTS(SELECT 1 FROM session_facts s WHERE s.session_id=f.session_id
         AND s.turn_id=f.turn_id AND s.kind='turnUndoSettled'
         AND json_extract(s.payload_json,'$.start')=+f.sequence)
       AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs e WHERE e.session_id=f.session_id
         AND e.state IN ('starting','running','terminating'))
     ORDER BY f.created_at,f.session_id,f.sequence LIMIT 1";

/// Reconcile the exact owner's plan inside runtime recovery's transaction.
/// Returns whether an unsettled intent was rolled back while still mutable;
/// the same transaction retires it before any send can pass the intent gate.
pub(crate) fn settle_live(
    tx: &Transaction<'_>,
    candidate: &super::super::RecoveryCandidate,
    now: i64,
) -> Result<bool, StoreError> {
    let Some(mut intent) = intent::pending(
        tx,
        candidate.owner.project_id.as_str(),
        candidate.owner.chat_id.as_str(),
    )?
    else {
        return Ok(false);
    };
    if intent.command.owner.session_id != candidate.owner.session_id
        || intent.command.owner.runtime_epoch != candidate.owner.runtime_epoch
    {
        return Err(StoreError::Corrupt("undo recovery owner"));
    }
    intent.command.now_millis = now;
    intent::rollback_in(tx, &intent.command)?;
    Ok(true)
}

/// Shutdown may park a runtime between its native reply and settlement.
/// Stream cold intents too; the live-epoch recovery scan cannot see them.
pub fn recover_parked(
    connection: &mut Connection,
    now: i64,
) -> Result<(usize, Option<ProjectionRevision>), StoreError> {
    let (mut recovered, mut latest) = (0, None);
    loop {
        let row: Option<(String, String)> = connection
            .query_row(RECOVER_PARKED_SQL, [], |row| row.try_into())
            .optional()?;
        let Some((project, chat)) = row else {
            return Ok((recovered, latest));
        };
        let tx = connection.transaction()?;
        let mut intent = intent::pending(&tx, &project, &chat)?
            .ok_or(StoreError::Corrupt("parked undo intent"))?;
        let command = &mut intent.command;
        command.now_millis = now;
        let (state, residency): (String, String) = tx.query_row(
            "SELECT s.state,s.residency FROM agent_sessions s
             JOIN session_runtime_epochs e ON e.session_id=s.id AND e.runtime_epoch=?2
             WHERE s.id=?1 AND e.state IN ('exited','failed','aborted')",
            params![
                command.owner.session_id.as_str(),
                command.owner.runtime_epoch.get() as i64
            ],
            |row| row.try_into(),
        )?;
        // Uncertain native effects are never resumed. A terminal
        // session already supplies that boundary and stays immutable.
        let terminal = matches!(state.as_str(), "failed" | "closed" | "incompatible");
        if !terminal && (state != "ready" || residency != "cold") {
            return Err(StoreError::Corrupt("parked undo owner"));
        }
        intent::release_reservation(&tx, command)?;
        let write = SessionWrite::begin(&tx, &*command, now)?;
        let revision = write.projection;
        intent::append_settled(&write, intent.sequence, "rolledBack")?;
        if !terminal {
            tx.execute(
                "DELETE FROM chat_session_heads WHERE session_id=?1",
                [intent.command.owner.session_id.as_str()],
            )?;
            tx.execute(
                "UPDATE agent_sessions SET state='failed',revision=revision+1,
                    projection_revision=?2,updated_at=?3,terminal_at=?3 WHERE id=?1",
                params![
                    intent.command.owner.session_id.as_str(),
                    revision.get() as i64,
                    now
                ],
            )?;
        }
        tx.execute(
            "UPDATE chats SET projection_revision=?3,updated_at=?4 WHERE project_id=?1 AND id=?2",
            params![project, chat, revision.get() as i64, now],
        )?;
        crate::store::facts::commit(tx)?;
        recovered += 1;
        latest = Some(revision);
    }
}
