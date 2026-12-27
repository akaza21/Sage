//! Restarts a Chat whose only native history was undone. A native thread
//! cannot be cut before its first Turn, and a session's thread is fixed
//! once it is bound, so the parked head is closed and a fresh head on the
//! same binding and model takes its place: its first activation starts a
//! new native session.

use sage_db::database::Database;

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::commit,
    session_resume::{
        ReplaceParkedSessionCommand, parked_head, replace_parked, unstarted_continuation,
    },
    turn_undo::{UndoneThread, pending_thread_rewind},
};

/// Replaces the parked head with a fresh `created` head on the same
/// binding, linked to nothing. Repeating it while that head is still
/// `created` returns it as a duplicate.
pub fn restart_undone_session(
    database: &Database,
    command: ReplaceParkedSessionCommand,
) -> Result<SessionMutation, StoreError> {
    let project = command.project_id.as_str();
    let chat = command.chat_id.as_str();
    let earlier = command.session_id.as_str();
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Conflict("session"))?;
    let transaction = connection.transaction()?;
    if let Some(restarted) = unstarted_continuation(&transaction, project, chat, earlier)? {
        return Ok(restarted);
    }
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let conflict = StoreError::Conflict("restartedSession");
    if pending_thread_rewind(&transaction, earlier)?
        .is_none_or(|rewind| rewind.thread != UndoneThread::Restart)
    {
        return Err(conflict);
    }
    let parked = parked_head(&transaction, project, chat, earlier)?.ok_or(conflict)?;
    let payload = serde_json::json!({"replacesSessionId": earlier});
    let session_id = replace_parked(
        &change,
        (&command, &parked),
        None,
        ("sessionRestarted", payload),
    )?;
    change.publish()?;
    let restarted = change.created(&session_id);
    commit(transaction)?;
    Ok(restarted)
}
