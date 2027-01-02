use super::{AcpService, SessionControlError};
use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{BindingId, CapabilitySnapshotV1, RewindTargets},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{StoreError, TurnUndoneCommand};

const COLD_REWIND_SUMMARY: &str = "Conversation undone; files unchanged";

impl AcpService {
    pub fn rewind_conversation_cold(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
        before: SageTurnId,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        let native_cut_key = sage_acp_store::load_native_turn_id(
            &self.database,
            project_id.as_str(),
            chat_id.as_str(),
            before.as_str(),
        )
        .ok()
        .flatten();
        self.rewind_conversation_cold_with(
            project_id,
            chat_id,
            session_id,
            before,
            |binding, external, turn| {
                let key = native_cut_key.as_deref().unwrap_or(turn);
                self.resolve_session_binding(binding)
                    .map_err(|_| "The conversation transcript is unavailable.".to_owned())?
                    .undo_cut(external, key)
                    .map_err(|error| error.to_string())
            },
        )
    }

    pub(super) fn rewind_conversation_cold_with<E: std::fmt::Display>(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
        before: SageTurnId,
        resolve_cut: impl FnOnce(&BindingId, &str, &str) -> Result<Option<String>, E>,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        let (binding, external, rewind_turns, latest_epoch) =
            sage_acp_store::load_cold_rewind_plan(
                &self.database,
                project_id.as_str(),
                chat_id.as_str(),
                session_id.as_str(),
                before.as_str(),
                |capabilities_json| {
                    let capabilities: CapabilitySnapshotV1 =
                        serde_json::from_str(capabilities_json)
                            .map_err(|_| SessionControlError::Unavailable)?;
                    let offer = capabilities.rewind;
                    if !offer.effects.conversation
                        || !offer.on_resume
                        || offer.targets == RewindTargets::LatestTurn
                    {
                        return Err(SessionControlError::Unavailable);
                    }
                    Ok(())
                },
            )
            .map_err(|error| match error {
                StoreError::RewindUnavailable { reason } => {
                    SessionControlError::Refused(SafeText::new("controlSummary", reason).ok())
                }
                StoreError::Conflict("session") => SessionControlError::Unavailable,
                _ => SessionControlError::RecoveryRequired(None),
            })??;

        let runtime_epoch = RuntimeEpoch::new(u64::try_from(latest_epoch.max(1)).unwrap_or(1))
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        let binding = BindingId::new("bindingId", binding)
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        let cut_at = resolve_cut(&binding, &external, before.as_str()).map_err(|error| {
            SessionControlError::Refused(SafeText::new("controlSummary", error.to_string()).ok())
        })?;
        let command = TurnUndoneCommand {
            owner: RuntimeOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
            },
            turn_id: before,
            rewind_turns,
            harness_reverted: false,
            cut_at,
            now_millis: sage_core::time::now_millis(),
        };
        let recorded = sage_acp_store::record_turn_undone(&self.database, &command)
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;

        if let Some(projection_revision) = recorded.published {
            let _ = self.publisher.publish_committed(ProjectionChangedV1 {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                projection_revision,
                child_projection_epoch: 0,
            });
        }

        Ok(SafeText::new("controlSummary", COLD_REWIND_SUMMARY).ok())
    }
}
