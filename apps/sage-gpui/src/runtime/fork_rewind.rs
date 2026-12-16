//! Native chat fork and conversation/file rewind runtime bridge (`H1`, `O4`).

use sage_acp_core::SessionControlError;
use sage_acp_protocol::contract::{SageAgentSessionId, SageChatId, SageProjectId, SageTurnId};
use sage_acp_protocol::lifecycle::Residency;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::{AppError, AppResult};
use sage_workbench_store::{ChatForkStore, ForkChatError};

use super::{BackendEvent, BackendRuntime};

fn bad_req(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

fn control_err(err: SessionControlError) -> AppError {
    match err {
        SessionControlError::Refused(Some(msg))
        | SessionControlError::RecoveryRequired(Some(msg)) => {
            AppError::InvalidRequest(msg.as_str().to_owned())
        }
        SessionControlError::Refused(None) => {
            AppError::InvalidRequest("The harness declined to rewind this turn.".into())
        }
        SessionControlError::Unavailable => AppError::InvalidRequest(
            "Rewind is not available for this turn in the current session state.".into(),
        ),
        SessionControlError::RecoveryRequired(None) => AppError::InvalidRequest(
            "Rewind could not be confirmed; reload the chat and try again.".into(),
        ),
        SessionControlError::Late => AppError::InvalidRequest(
            "This turn changed before rewind ran; reload and try again.".into(),
        ),
    }
}

impl BackendRuntime {
    /// Forks `chat_id` at `turn_id` through the native harness session and persists
    /// a linked child chat (`chat_lineage.forked_from`) in SQLite.
    pub fn fork_chat_from_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        let pid = SageProjectId::parse(project_id).map_err(bad_req)?;
        let cid = SageChatId::parse(chat_id).map_err(bad_req)?;
        let tid = SageTurnId::parse(turn_id).map_err(bad_req)?;
        let source =
            sage_acp_store::fork_source(&self.inner.database, &pid, &cid, &tid).map_err(|_| {
                bad_req("This turn cannot be forked right now; start or finish the chat first.")
            })?;
        let external = self
            .inner
            .acp
            .fork_native_session(&source)
            .map_err(bad_req)?;
        let layout = self.current_layout_for(project_id);
        match self
            .inner
            .database
            .create_fork_chat(&layout, &source, &external)
        {
            Ok(child_id) => {
                let _ = self.inner.acp.release_native_fork(&source, &external, true);
                self.invalidate_layout_cache();
                Ok(child_id)
            }
            Err(ForkChatError::Refused(err)) => {
                let _ = self
                    .inner
                    .acp
                    .release_native_fork(&source, &external, false);
                Err(err)
            }
            Err(ForkChatError::CommitUnknown(err)) => Err(err),
        }
    }

    /// Rewinds `chat_id` to right before `turn_id` (cutting `turn_id` and later turns),
    /// using the live session when hot or cold resume-cut when supported and `restore_files` is false.
    pub fn rewind_chat_to_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        restore_files: bool,
    ) -> AppResult<Option<String>> {
        let pid = SageProjectId::parse(project_id).map_err(bad_req)?;
        let cid = SageChatId::parse(chat_id).map_err(bad_req)?;
        let sid = SageAgentSessionId::parse(session_id).map_err(bad_req)?;
        let tid = SageTurnId::parse(turn_id).map_err(bad_req)?;
        let page = self
            .inner
            .acp
            .load_chat_page(pid.clone(), cid.clone(), None)
            .map_err(bad_req)?;
        let hot_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == sid && s.residency == Residency::Hot)
            .and_then(|s| s.runtime_epoch);
        let summary = if let Some(runtime_epoch) = hot_epoch {
            let owner = RuntimeOwner {
                project_id: pid,
                chat_id: cid,
                session_id: sid,
                runtime_epoch,
            };
            self.inner
                .tokio
                .block_on(
                    self.inner
                        .acp
                        .rewind_conversation(&owner, tid, restore_files),
                )
                .map_err(control_err)?
        } else if !restore_files {
            self.inner
                .acp
                .rewind_conversation_cold(&pid, &cid, &sid, tid)
                .map_err(control_err)?
        } else {
            return Err(bad_req(
                "Resume this chat before rewinding with file restore.",
            ));
        };
        self.emit(BackendEvent::ProjectionChanged {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        });
        Ok(summary.map(|s| s.as_str().to_owned()))
    }
}
