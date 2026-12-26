use super::{file_rewind, stored_session::keys, *};
use sage_acp_protocol::{
    contract::{SafeText, SageTurnId},
    intent::{CapabilitySnapshotV1, RewindCapability, RewindTargets},
    scheduler::RuntimeOwner,
    session_control::SessionControl,
};
use sage_acp_store::{TurnUndoneCommand, UndoneThread};

mod cold;
mod route;
use route::Rewind;

impl AcpService {
    pub(super) fn turn_undo(
        &self,
        owner: &RuntimeOwner,
        capabilities: &CapabilitySnapshotV1,
        turn: &str,
    ) -> Result<Option<TurnUndo>, StoreError> {
        let Some(undo) = TurnUndo::from_capability(capabilities.rewind) else {
            return Ok(None);
        };
        let withheld = sage_acp_store::undo_withheld(
            &self.database,
            owner.session_id.as_str(),
            turn,
            capabilities
                .rewind
                .runtime_checkpoint
                .then_some(owner.runtime_epoch.get()),
        )?;
        Ok((!withheld).then_some(undo))
    }

    pub(crate) fn undoable_turn(
        &self,
        owner: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<Option<TurnUndo>, StoreError> {
        let (project, chat, session) = keys(owner);
        let Some(capabilities) = sage_acp_store::undoable_turn_capabilities(
            &self.database,
            project,
            chat,
            session,
            turn.as_str(),
        )?
        else {
            return Ok(None);
        };
        let capabilities = serde_json::from_str(&capabilities)
            .map_err(|_| StoreError::Corrupt("rewind capabilities"))?;
        self.turn_undo(owner, &capabilities, turn.as_str())
    }

    pub async fn rewind_conversation(
        &self,
        owner: &RuntimeOwner,
        before: SageTurnId,
        files: bool,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        self.apply_rewind(owner, before, Rewind::Conversation { files })
            .await
    }

    async fn apply_rewind(
        &self,
        owner: &RuntimeOwner,
        turn_id: SageTurnId,
        mut mode: Rewind,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        let claim = self.claim_undo_lane(owner)?;
        sage_acp_store::ensure_turn_undo_settled(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        )
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;

        let rewind = match mode {
            Rewind::Conversation { .. } => Some(self.session_rewind(owner)?),
            Rewind::Undo { .. } => None,
        };
        let undo = match rewind {
            Some(rewind) if rewind.targets != RewindTargets::LatestTurn => {
                TurnUndo::from_capability(rewind)
            }
            _ => self
                .undoable_turn(owner, &turn_id)
                .map_err(|_| SessionControlError::RecoveryRequired(None))?,
        }
        .ok_or(SessionControlError::Unavailable)?;
        if rewind.is_some_and(|rewind| rewind.targets == RewindTargets::LatestTurn)
            && mode == (Rewind::Conversation { files: false })
        {
            mode = Rewind::Undo { keep_files: false };
        }
        let stored =
            sage_acp_store::session_binding_and_external(&self.database, owner.session_id.as_str());
        let (binding, external) = stored
            .ok()
            .flatten()
            .and_then(|(binding, external)| {
                Some((BindingId::new("bindingId", binding).ok()?, external))
            })
            .ok_or(SessionControlError::RecoveryRequired(None))?;
        let (command, summary, restored) = self
            .rewind_turn(
                TurnRewind {
                    owner,
                    turn_id: &turn_id,
                    undo,
                    cut: || self.undo_cut(&binding, &external, turn_id.as_str()),
                },
                mode,
                &mut |control| self.session_control_reply(owner.clone(), control),
            )
            .await?;
        let recorded = sage_acp_store::record_turn_undone(&self.database, &command).ok();
        let Some(recorded) = recorded else {
            self.recover_undo_runtime(owner);
            return Err(file_rewind::staged_error(
                restored,
                SessionControlError::RecoveryRequired(None),
            ));
        };
        if let Some(projection_revision) = recorded.published {
            self.publish(owner, projection_revision);
        }
        drop(claim);
        if recorded.thread == UndoneThread::Reverted || self.runs_background_tasks(owner) {
            return Ok(summary);
        }
        if let Err(refusal) = self.park_undone_runtime(owner).await {
            tracing::warn!(?refusal, "the runtime that undid a turn is not yet parked");
        }
        Ok(summary)
    }

    fn undo_cut(
        &self,
        binding: &BindingId,
        external: &str,
        turn: &str,
    ) -> Result<Option<String>, SessionControlError> {
        self.resolve_session_binding(binding)
            .map_err(|_| file_rewind::refusal("The conversation transcript is unavailable."))?
            .agent
            .undo_cut(external, turn)
            .map_err(|error| file_rewind::refusal(&error.to_string()))
    }

    fn prepare_rewind(
        &self,
        rewind: TurnRewind<'_, impl FnOnce() -> Result<Option<String>, SessionControlError>>,
        conversation_only: bool,
    ) -> Result<(TurnUndoneCommand, SessionControl), SessionControlError> {
        let TurnRewind {
            owner,
            turn_id,
            undo,
            cut,
        } = rewind;
        let control = if conversation_only {
            SessionControl::RewindConversation {
                before: self.rewind_target(owner, turn_id)?,
            }
        } else {
            SessionControl::UndoTurn {
                turn_id: turn_id.clone(),
            }
        };
        let harness_reverted = undo.reverts_thread;
        let cut_at = if harness_reverted { None } else { cut()? };
        let mut rewind_turns = Vec::new();
        if conversation_only {
            let (project, chat, session) = keys(owner);
            let turn = turn_id.as_str();
            rewind_turns =
                sage_acp_store::rewind_suffix(&self.database, project, chat, session, turn)
                    .map_err(|_| SessionControlError::Unavailable)?;
        }
        let command = TurnUndoneCommand {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
            rewind_turns,
            harness_reverted,
            cut_at,
            now_millis: sage_core::time::now_millis(),
        };
        sage_acp_store::start_turn_undo_intent(&self.database, &command)
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        Ok((command, control))
    }

    pub(super) fn abandon_staged(
        &self,
        owner: &RuntimeOwner,
        command: &TurnUndoneCommand,
        error: SessionControlError,
    ) -> SessionControlError {
        if matches!(
            error,
            SessionControlError::Refused(_) | SessionControlError::Unavailable
        ) && sage_acp_store::rollback_turn_undo_intent(&self.database, command).is_ok()
        {
            return error;
        }
        self.recover_undo_runtime(owner);
        SessionControlError::RecoveryRequired(None)
    }

    fn recover_undo_runtime(&self, owner: &RuntimeOwner) {
        if let Some(lane) = self.lane_for(owner)
            && let Ok(host) = lane.runtime.for_owner(owner)
        {
            self.retain_config_effect_recovery(owner, &host);
        }
    }

    pub fn holds_undone_turn(&self, owner: &RuntimeOwner) -> Result<bool, StoreError> {
        sage_acp_store::ensure_turn_undo_settled(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        )?;
        let rewind =
            sage_acp_store::load_pending_thread_rewind(&self.database, owner.session_id.as_str())?;
        Ok(rewind.is_some_and(|rewind| rewind.held_by(owner.runtime_epoch)))
    }

    fn runs_background_tasks(&self, owner: &RuntimeOwner) -> bool {
        let (project, chat, session) = keys(owner);
        let epoch = Some(owner.runtime_epoch.get());
        sage_acp_store::session_surface_view(&self.database, project, chat, session, epoch).map_or(
            true,
            |view| {
                view.is_some_and(|view| {
                    let mut activities = view.activities.iter();
                    activities.any(|activity| !activity.state.is_terminal())
                })
            },
        )
    }

    async fn park_undone_runtime(&self, owner: &RuntimeOwner) -> Result<(), ChatRuntimeRelease> {
        self.release_chat_runtime_until(
            &owner.project_id,
            &owner.chat_id,
            sage_acp_runtime::RuntimeHost::close_deadline(),
            || self.holds_undone_turn(owner).unwrap_or(true),
        )
        .await
    }
}

struct TurnRewind<'a, C> {
    owner: &'a RuntimeOwner,
    turn_id: &'a SageTurnId,
    undo: TurnUndo,
    cut: C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnUndo {
    pub(super) keeps_files: bool,
    reverts_thread: bool,
}

impl TurnUndo {
    fn from_capability(capability: RewindCapability) -> Option<Self> {
        capability.effects.conversation.then_some(Self {
            keeps_files: !capability.effects.files,
            reverts_thread: !capability.on_resume,
        })
    }
}

#[cfg(test)]
#[path = "turn_undo_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "turn_undo_files_tests.rs"]
mod files_tests;
