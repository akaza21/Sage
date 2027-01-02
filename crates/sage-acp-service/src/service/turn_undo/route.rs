use super::{AcpService, SessionControlError, TurnUndo, file_rewind};
use sage_acp_core::NativeRpcReply;
use sage_acp_protocol::{
    contract::{SafeText, SageTurnId},
    scheduler::RuntimeOwner,
    session_control::{ConversationTarget, SessionControl},
};
use sage_acp_store::{StoreError, TurnUndoneCommand};

pub(super) const FILES_STAY: &str = "Last turn removed; files stay as they are.";
pub(super) const FILES_NOT_RESTORED: &str = "This turn can't be undone without restoring its files, which Sage can't check. Files were not restored.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rewind {
    Undo { keep_files: bool },
    Conversation { files: bool },
}

type Staged = (TurnUndoneCommand, Option<SafeText<512>>, bool);

impl AcpService {
    pub(super) async fn rewind_turn<E: std::fmt::Display>(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        undo: TurnUndo,
        mode: Rewind,
        control: file_rewind::Control<'_>,
        resolve_cut: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<Staged, SessionControlError> {
        let checked = file_rewind::offers_file_rewind(self.session_rewind(owner)?);
        let conversation_only = match mode {
            Rewind::Conversation { files: true } | Rewind::Undo { keep_files: true }
                if !checked =>
            {
                return Err(SessionControlError::Unavailable);
            }
            Rewind::Conversation { files: false } => true,
            Rewind::Undo { .. } if !checked => false,
            Rewind::Conversation { files: true } => {
                let target = self.rewind_target(owner, turn_id)?;
                return self
                    .checked(owner, turn_id, undo, true, &target, control, resolve_cut)
                    .await;
            }
            Rewind::Undo { keep_files } => {
                return match self.undo_target(owner, turn_id)? {
                    Some(target) if !keep_files => {
                        self.checked(owner, turn_id, undo, false, &target, control, resolve_cut)
                            .await
                    }
                    _ => self.undo_keeping_files(owner, turn_id, undo, resolve_cut),
                };
            }
        };
        let (command, native) =
            self.prepare_rewind(owner, turn_id.clone(), undo, conversation_only, resolve_cut)?;
        match control(native) {
            Ok(NativeRpcReply::Controlled(summary)) => Ok((command, summary, false)),
            Ok(_) => Err(self.abandon_staged(
                owner,
                &command,
                SessionControlError::RecoveryRequired(None),
            )),
            Err(error) => Err(self.abandon_staged(owner, &command, error)),
        }
    }

    fn undo_target(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<Option<ConversationTarget>, SessionControlError> {
        match sage_acp_store::load_rewind_target(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            turn_id.as_str(),
        ) {
            Ok(target) => Ok(Some(target)),
            Err(StoreError::RewindUnavailable { .. } | StoreError::Conflict("rewindTarget")) => {
                Ok(None)
            }
            Err(_) => Err(SessionControlError::Unavailable),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "distinct required inputs; a parameter struct would only rename them"
    )]
    async fn checked<E: std::fmt::Display>(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        undo: TurnUndo,
        conversation_only: bool,
        target: &ConversationTarget,
        control: file_rewind::Control<'_>,
        resolve_cut: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<Staged, SessionControlError> {
        let cut = SessionControl::RewindConversation {
            before: target.clone(),
        };
        self.rewind_files_then_cut(owner, target, control, || {
            self.prepare_rewind(owner, turn_id.clone(), undo, conversation_only, resolve_cut)
                .map(|(command, _)| (command, cut))
        })
        .await
    }

    fn undo_keeping_files<E: std::fmt::Display>(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        undo: TurnUndo,
        resolve_cut: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<Staged, SessionControlError> {
        if undo.reverts_thread {
            return Err(file_rewind::refusal(FILES_NOT_RESTORED));
        }
        let (command, _) = self.prepare_rewind(owner, turn_id.clone(), undo, false, resolve_cut)?;
        Ok((
            command,
            SafeText::new("controlSummary", FILES_STAY).ok(),
            false,
        ))
    }

    pub(super) fn prepare_fork_rebind_rewind(
        &self,
        owner: &RuntimeOwner,
        turn_id: SageTurnId,
        control: file_rewind::Control<'_>,
    ) -> Result<(sage_acp_store::ForkRewindCommand, Option<SafeText<512>>), SessionControlError>
    {
        let before = self.rewind_target(owner, &turn_id)?;
        let rewind_turns = sage_acp_store::rewind_suffix(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            turn_id.as_str(),
        )
        .map_err(|_| SessionControlError::Unavailable)?;
        let (new_external_session_id, summary) =
            match control(SessionControl::RewindConversation { before })? {
                NativeRpcReply::RewoundTo(new_ext) => (Some(new_ext), None),
                NativeRpcReply::Controlled(summary) => (None, summary),
                _ => return Err(SessionControlError::RecoveryRequired(None)),
            };
        Ok((
            sage_acp_store::ForkRewindCommand {
                owner: owner.clone(),
                turn_id,
                rewind_turns,
                new_external_session_id,
                now_millis: sage_core::time::now_millis(),
            },
            summary,
        ))
    }
}
