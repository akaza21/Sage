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
        let source = sage_acp_store::fork_source(&self.inner.database, &pid, &cid, &tid)
            .or_else(|_| {
                // FF4: allow forking an inherited parent turn shown inside a forked child chat.
                let mut cur = cid.clone();
                for _ in 0..4 {
                    let parent = self
                        .inner
                        .acp
                        .load_chat_page(pid.clone(), cur, None)
                        .ok()
                        .and_then(|p| p.forked_from);
                    let Some(parent_id) = parent else { break };
                    if let Ok(found) =
                        sage_acp_store::fork_source(&self.inner.database, &pid, &parent_id, &tid)
                    {
                        return Ok(found);
                    }
                    cur = parent_id;
                }
                Err(sage_acp_store::StoreError::Conflict {
                    resource: "forkSource",
                })
            })
            .map_err(|_| {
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
                if let Ok(child_cid) = SageChatId::parse(child_id.clone())
                    && let Ok(child_page) = self.inner.acp.load_chat_page(pid, child_cid, None)
                    && let Some(child_sid) = child_page.current_session_id
                {
                    let _ = self.inner.settings.carry_chat_access(
                        source.session_id.as_str(),
                        child_sid.as_str(),
                        sage_core::time::now_millis(),
                    );
                }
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
    ) -> AppResult<(Option<String>, Option<sage_acp_store::AcpChatPage>)> {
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
        let refreshed = self.load_chat_page(project_id, chat_id).ok();
        Ok((summary.map(|s| s.as_str().to_owned()), refreshed))
    }

    /// Appends inherited parent turns up to the fork boundary onto a forked child chat page (`CC1`).
    pub(super) fn append_inherited_fork_turns(
        &self,
        project: &SageProjectId,
        page: &mut sage_acp_store::AcpChatPage,
    ) {
        const MAX_FORK_HOPS: usize = 4;
        const PAGE_TURN_CAP: usize = 20;
        let mut child_id = page.chat_id.clone();
        let mut parent_opt = page.forked_from.clone();
        let mut combined = page.turns.as_slice().to_vec();
        let mut combined_sessions = page.sessions.as_slice().to_vec();
        let mut seen: std::collections::HashSet<String> =
            combined.iter().map(|t| t.id.as_str().to_owned()).collect();
        let mut seen_sessions: std::collections::HashSet<String> = combined_sessions
            .iter()
            .map(|s| s.id.as_str().to_owned())
            .collect();
        for _ in 0..MAX_FORK_HOPS {
            let Some(parent_id) = parent_opt.take() else {
                break;
            };
            if combined.len() >= PAGE_TURN_CAP {
                break;
            }
            let Ok(parent_page) = sage_acp_store::load_fork_history(
                &self.inner.database,
                project.clone(),
                parent_id.clone(),
                child_id.clone(),
                None,
            ) else {
                break;
            };
            for sess in parent_page.sessions.as_slice() {
                if seen_sessions.insert(sess.id.as_str().to_owned()) {
                    combined_sessions.push(sess.clone());
                }
            }
            for turn in parent_page.turns.as_slice() {
                if combined.len() >= PAGE_TURN_CAP {
                    break;
                }
                if seen.insert(turn.id.as_str().to_owned()) {
                    combined.push(turn.clone());
                }
            }
            child_id = parent_id;
            parent_opt = parent_page.forked_from;
        }
        if combined.len() > page.turns.as_slice().len()
            && let Ok(bounded) = sage_acp_protocol::contract::BoundedVec::new("turns", combined)
        {
            page.turns = bounded;
        }
        if combined_sessions.len() > page.sessions.as_slice().len()
            && let Ok(bounded) =
                sage_acp_protocol::contract::BoundedVec::new("sessions", combined_sessions)
        {
            page.sessions = bounded;
        }
    }
}
