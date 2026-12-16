//! Native chat fork and conversation/file rewind runtime bridge (`H1`, `O4`).

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::Residency;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::ActivateSessionCommand;
use sage_core::error::{AppError, AppResult};
use sage_workbench_store::{ChatForkStore, ForkChatError};

use super::model_discovery::DirectProjectRoots;
use super::session_lifecycle::{invalid_request as bad_req, session_control_err as control_err};
use super::{BackendEvent, BackendRuntime};

impl BackendRuntime {
    /// Wakes a cold chat head session so native fork or lazy restart re-fork can run (`P2-1`, `P2-3`).
    pub(super) async fn wake_cold_session_for_fork(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
    ) -> AppResult<()> {
        self.sync_active_project_to_acp();
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(bad_req)?;
        let sess = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| &s.id == session_id)
            .ok_or_else(|| bad_req("Parent session not found."))?;
        if sess.residency == Residency::Hot {
            return Ok(());
        }
        let runtime_epoch = sess
            .next_runtime_epoch
            .or(sess.runtime_epoch)
            .ok_or_else(|| bad_req("Parent session cannot be resumed right now."))?;
        let binding = BindingId::new("bindingId", sess.binding_id.as_str()).map_err(bad_req)?;
        let admitted = self.resolve_binding_or_heal(&binding).await?;
        let roots = DirectProjectRoots {
            project_id: project_id.clone(),
            generation: ProjectGeneration::new(1).map_err(bad_req)?,
        };
        let project_root = admitted
            .project_root(&self.inner.database, &roots)
            .map_err(bad_req)?;
        let artifact_digest = admitted.identity().binding_digest_hex.to_owned();
        let access_mode = self
            .inner
            .settings
            .chat_access(session_id.as_str())
            .ok()
            .flatten()
            .unwrap_or(SessionAccessMode::WorkspaceWrite);
        let cmd = ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: session_id.clone(),
            runtime_epoch,
            artifact_digest,
            now_millis: sage_core::time::now_millis(),
        };
        self.inner
            .acp
            .activate_session_with_full_access(
                admitted,
                cmd,
                project_root,
                Some(access_mode == SessionAccessMode::FullAccess),
            )
            .await
            .map_err(|e| bad_req(e.user_message()))?;
        Ok(())
    }

    /// Re-forks an unstarted forked child from its durable `chat_lineage` parent when a cold
    /// `thread/resume` fails after an app restart (`P2-1`).
    pub(super) async fn refork_unstarted_child_from_lineage(
        &self,
        project_id: &SageProjectId,
        child_chat_id: &SageChatId,
        child_session_id: &SageAgentSessionId,
    ) -> AppResult<SageAgentSessionId> {
        let lineage =
            sage_acp_store::fork_lineage_for_child(&self.inner.database, project_id, child_chat_id)
                .map_err(bad_req)?
                .ok_or_else(|| {
                    bad_req("The forked conversation could not be reopened after restart.")
                })?;
        self.wake_cold_session_for_fork(
            project_id,
            &lineage.parent_chat_id,
            &lineage.source_session_id,
        )
        .await?;
        let source = sage_acp_store::fork_source(
            &self.inner.database,
            project_id,
            &lineage.parent_chat_id,
            &lineage.source_turn_id,
        )
        .map_err(|_| bad_req("The forked conversation could not be reopened after restart."))?;
        let fresh_ext =
            self.inner.acp.fork_native_session(&source).map_err(|_| {
                bad_req("The forked conversation could not be reopened after restart.")
            })?;
        let rebound_sid = sage_acp_store::rebind_fork_external_session(
            &self.inner.database,
            project_id,
            child_chat_id,
            child_session_id,
            &fresh_ext,
            sage_core::time::now_millis(),
        )
        .map_err(|_| {
            let _ = self
                .inner
                .acp
                .release_native_fork(&source, &fresh_ext, false);
            bad_req("The forked conversation could not be reopened after restart.")
        })?;
        let _ = self
            .inner
            .acp
            .release_native_fork(&source, &fresh_ext, true);
        Ok(rebound_sid)
    }

    /// Retries activating a cold unstarted fork child after lazily re-forking from its durable
    /// parent lineage (`P2-1`), keeping `acp.rs` concise.
    pub(super) async fn retry_unstarted_fork_activation(
        &self,
        binding: &BindingId,
        proj_id: &SageProjectId,
        chat_typed: &SageChatId,
        session_id: &SageAgentSessionId,
        fallback_epoch: sage_acp_protocol::contract::RuntimeEpoch,
        want_full_access: bool,
    ) -> AppResult<RuntimeOwner> {
        const REOPEN_ERR: &str = "The forked conversation could not be reopened after restart. Try starting a new fork from the parent chat.";
        let rebound_sid = match self
            .refork_unstarted_child_from_lineage(proj_id, chat_typed, session_id)
            .await
        {
            Ok(sid) => sid,
            Err(refork_err) => {
                tracing::warn!(%refork_err, "lazy re-fork from lineage failed");
                return Err(AppError::InvalidRequest(REOPEN_ERR.into()));
            }
        };
        let refreshed = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(|_| AppError::InvalidRequest(REOPEN_ERR.into()))?;
        let retry_epoch = refreshed
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == rebound_sid)
            .and_then(|s| s.next_runtime_epoch.or(s.runtime_epoch))
            .unwrap_or(fallback_epoch);
        let admitted_retry = self
            .resolve_binding_or_heal(binding)
            .await
            .map_err(|_| AppError::InvalidRequest(REOPEN_ERR.into()))?;
        let roots = DirectProjectRoots {
            project_id: proj_id.clone(),
            generation: ProjectGeneration::new(1)
                .map_err(|_| AppError::InvalidRequest(REOPEN_ERR.into()))?,
        };
        let retry_root = admitted_retry
            .project_root(&self.inner.database, &roots)
            .map_err(|_| AppError::InvalidRequest(REOPEN_ERR.into()))?;
        let retry_cmd = ActivateSessionCommand {
            project_id: proj_id.clone(),
            chat_id: chat_typed.clone(),
            expected_projection_revision: refreshed.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: rebound_sid,
            runtime_epoch: retry_epoch,
            artifact_digest: admitted_retry.identity().binding_digest_hex.to_owned(),
            now_millis: sage_core::time::now_millis(),
        };
        self.inner
            .acp
            .activate_session_with_full_access(
                admitted_retry,
                retry_cmd,
                retry_root,
                Some(want_full_access),
            )
            .await
            .map_err(|_| AppError::InvalidRequest(REOPEN_ERR.into()))
    }

    /// Forks `chat_id` at `turn_id` through the native harness session and persists
    /// a linked child chat (`chat_lineage.forked_from`) in SQLite. Wakes a cold source or
    /// parent session automatically (`P2-3`/`GG6`).
    pub fn fork_chat_from_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        let pid = SageProjectId::parse(project_id).map_err(bad_req)?;
        let cid = SageChatId::parse(chat_id).map_err(bad_req)?;
        let tid = SageTurnId::parse(turn_id).map_err(bad_req)?;
        let (target_cid, target_sid) =
            sage_acp_store::resolve_fork_lineage_chat(&self.inner.database, &pid, &cid, &tid)
                .map_err(bad_req)?
                .ok_or_else(|| {
                    bad_req("This turn cannot be forked right now; start or finish the chat first.")
                })?;
        let source = match sage_acp_store::fork_source(
            &self.inner.database,
            &pid,
            &target_cid,
            &tid,
        ) {
            Ok(found) => found,
            Err(_) => {
                self.inner.tokio.block_on(self.wake_cold_session_for_fork(
                    &pid,
                    &target_cid,
                    &target_sid,
                ))?;
                sage_acp_store::fork_source(&self.inner.database, &pid, &target_cid, &tid).map_err(
                    |_| {
                        bad_req(
                            "This turn cannot be forked right now; start or finish the chat first.",
                        )
                    },
                )?
            }
        };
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
