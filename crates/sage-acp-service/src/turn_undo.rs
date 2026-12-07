use sage_acp_core::errors::SessionControlError;
use sage_acp_protocol::{contract::SageTurnId, scheduler::RuntimeOwner};

pub(crate) fn stage_turn_undo<E: std::fmt::Display>(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
    turn_id: SageTurnId,
    harness_reverted: bool,
    conversation_only: bool,
    resolve_cut: impl FnOnce() -> Result<Option<String>, E>,
) -> Result<sage_acp_store::store::TurnUndoneCommand, SessionControlError> {
    let cut_at = if harness_reverted {
        None
    } else {
        resolve_cut().map_err(|error| {
            SessionControlError::Refused(
                sage_acp_protocol::contract::SafeText::new("controlSummary", error.to_string())
                    .ok(),
            )
        })?
    };
    let command = sage_acp_store::store::TurnUndoneCommand {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        rewind_turns: if conversation_only {
            sage_acp_store::store::rewind::suffix(
                &database.connection(),
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                turn_id.as_str(),
            )
            .map_err(|_| SessionControlError::Unavailable)?
        } else {
            Vec::new()
        },
        turn_id,
        harness_reverted,
        cut_at,
        now_millis: sage_core::time::now_millis(),
    };
    let mut connection = database
        .write_connection()
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;
    sage_acp_store::store::turn_undo::intent::start(&mut connection, &command)
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;
    Ok(command)
}
