use super::{AcpService, SessionControlError, TurnRewind, file_rewind};
use crate::service::session_control::controlled;
use sage_acp_protocol::session_control::ConversationTarget;
use sage_acp_store::StoreError;

pub(super) const FILES_STAY: &str = "Last turn removed; files stay as they are.";
pub(super) const FILES_NOT_RESTORED: &str = "This turn can't be undone without restoring its files, which Sage can't check. Files were not restored.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rewind {
    Undo { keep_files: bool },
    Conversation { files: bool },
}

impl AcpService {
    pub(super) async fn rewind_turn(
        &self,
        rewind: TurnRewind<'_, impl FnOnce() -> Result<Option<String>, SessionControlError>>,
        mode: Rewind,
        control: file_rewind::Control<'_>,
    ) -> Result<file_rewind::StagedRewind, SessionControlError> {
        let owner = rewind.owner;
        let checked = file_rewind::offers_file_rewind(self.session_rewind(owner)?);
        let conversation_only = matches!(mode, Rewind::Conversation { .. });
        let files = match mode {
            Rewind::Conversation { files: true } | Rewind::Undo { keep_files: true }
                if !checked =>
            {
                return Err(SessionControlError::Unavailable);
            }
            Rewind::Conversation { files: true } => {
                Some(self.rewind_target(owner, rewind.turn_id)?)
            }
            Rewind::Undo { keep_files } if checked => {
                let target = self.undo_target(&rewind)?.filter(|_| !keep_files);
                if target.is_none() {
                    return self.undo_keeping_files(rewind);
                }
                target
            }
            _ => None,
        };
        if let Some(target) = files {
            return self
                .rewind_files_then_cut(owner, target, control, || {
                    Ok(self.prepare_rewind(rewind, conversation_only)?.0)
                })
                .await;
        }
        let (command, native) = self.prepare_rewind(rewind, conversation_only)?;
        match controlled(control(native)) {
            Ok(summary) => Ok((command, summary, false)),
            Err(error) => Err(self.abandon_staged(owner, &command, error)),
        }
    }

    fn undo_target<C>(
        &self,
        rewind: &TurnRewind<'_, C>,
    ) -> Result<Option<ConversationTarget>, SessionControlError> {
        match self.load_rewind_target(rewind.owner, rewind.turn_id) {
            Ok(target) => Ok(Some(target)),
            Err(StoreError::RewindUnavailable { .. } | StoreError::Conflict("rewindTarget")) => {
                Ok(None)
            }
            Err(_) => Err(SessionControlError::Unavailable),
        }
    }

    fn undo_keeping_files(
        &self,
        rewind: TurnRewind<'_, impl FnOnce() -> Result<Option<String>, SessionControlError>>,
    ) -> Result<file_rewind::StagedRewind, SessionControlError> {
        if rewind.undo.reverts_thread {
            return Err(file_rewind::refusal(FILES_NOT_RESTORED));
        }
        let (command, _) = self.prepare_rewind(rewind, false)?;
        Ok((command, file_rewind::summary(FILES_STAY), false))
    }
}
