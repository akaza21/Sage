//! Native chat fork, rewind, and cold session wake operations.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::Residency;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::AcpChatPage;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;
use sage_workbench_store::{ChatForkStore, ForkChatError, WorkbenchStore};

use crate::acp_fork_lineage::session_control_err;

use crate::acp_session::{
    ColdActivateError, ColdActivateRequest, format_activation_error, invalid_request as bad_req,
};
use crate::local_engine::LocalHostEngine;

fn hot_epoch(page: &AcpChatPage, session_id: &SageAgentSessionId) -> Option<RuntimeEpoch> {
    page.sessions
        .as_slice()
        .iter()
        .find(|s| &s.id == session_id && s.residency == Residency::Hot)
        .and_then(|s| s.runtime_epoch)
}

pub(crate) use crate::engine_dto_types::HeldSends;

impl LocalHostEngine {
    pub(crate) fn hold_sends(&self, chat_id: &str) -> HeldSends {
        let chat_id = chat_id.to_owned();
        self.inner
            .chats_holding_sends
            .send_modify(|held| held.push(chat_id.clone()));
        HeldSends {
            chats_holding_sends: self.inner.chats_holding_sends.clone(),
            chat_id,
        }
    }

    pub fn holds_sends(&self, chat_id: &str) -> bool {
        let held = self.inner.chats_holding_sends.borrow();
        held.iter().any(|held| held == chat_id)
    }

    pub(crate) async fn wait_until_sendable(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
    ) {
        let mut held = self.inner.chats_holding_sends.subscribe();
        let _ = held
            .wait_for(|held| !held.iter().any(|held| held == chat_id.as_str()))
            .await;
        self.inner
            .acp
            .wait_until_turn_settled(project_id, chat_id)
            .await;
    }

    pub(crate) async fn wake_session(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
    ) -> AppResult<RuntimeOwner> {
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
            .ok_or_else(|| bad_req("Session not found."))?;
        if let Some(runtime_epoch) = hot_epoch(&page, session_id) {
            return Ok(RuntimeOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
            });
        }
        let runtime_epoch = sess
            .next_runtime_epoch
            .or(sess.runtime_epoch)
            .ok_or_else(|| bad_req("This session cannot be resumed right now."))?;
        let binding = BindingId::new("bindingId", sess.binding_id.as_str()).map_err(bad_req)?;
        let access_mode = self
            .settings()
            .chat_access(session_id.as_str())
            .ok()
            .flatten()
            .unwrap_or(SessionAccessMode::WorkspaceWrite);
        self.activate_cold_session(ColdActivateRequest {
            binding: &binding,
            admitted: None,
            project_id,
            chat_id,
            projection_revision: page.projection_revision,
            session_id,
            runtime_epoch,
            want_full_access: access_mode == SessionAccessMode::FullAccess,
        })
        .await
        .map_err(|e| match e {
            ColdActivateError::Setup(err) => err,
            ColdActivateError::Session(err) => format_activation_error(self, binding.as_str(), err),
        })
    }

    pub(crate) async fn refork_unstarted_child_from_lineage(
        &self,
        project_id: &SageProjectId,
        child_chat_id: &SageChatId,
        child_session_id: &SageAgentSessionId,
    ) -> AppResult<SageAgentSessionId> {
        let lineage =
            sage_acp_store::fork_lineage_for_child(self.database(), project_id, child_chat_id)
                .map_err(bad_req)?
                .ok_or_else(|| {
                    bad_req("The forked conversation could not be reopened after restart.")
                })?;
        self.wake_session(
            project_id,
            &lineage.parent_chat_id,
            &lineage.source_session_id,
        )
        .await?;
        let source = sage_acp_store::fork_source(
            self.database(),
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
            self.database(),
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

    pub(crate) async fn retry_unstarted_fork_activation(
        &self,
        binding: &BindingId,
        proj_id: &SageProjectId,
        chat_typed: &SageChatId,
        session_id: &SageAgentSessionId,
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
            .ok_or_else(|| AppError::InvalidRequest(REOPEN_ERR.into()))?;
        self.activate_cold_session(ColdActivateRequest {
            binding,
            admitted: None,
            project_id: proj_id,
            chat_id: chat_typed,
            projection_revision: refreshed.projection_revision,
            session_id: &rebound_sid,
            runtime_epoch: retry_epoch,
            want_full_access,
        })
        .await
        .map_err(|e| match e {
            ColdActivateError::Setup(err) => err,
            ColdActivateError::Session(err) if err.is_session_resume_failure() => {
                AppError::InvalidRequest(REOPEN_ERR.into())
            }
            ColdActivateError::Session(err) => format_activation_error(self, binding.as_str(), err),
        })
    }

    pub fn fork_chat_from_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        self.block_on_tokio(self.fork_chat_from_turn_async(project_id, chat_id, turn_id))
    }

    pub async fn fork_chat_from_turn_async(
        &self,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        let pid = SageProjectId::parse(project_id).map_err(bad_req)?;
        let cid = SageChatId::parse(chat_id).map_err(bad_req)?;
        let tid = SageTurnId::parse(turn_id).map_err(bad_req)?;
        let (target_cid, target_sid) =
            sage_acp_store::resolve_fork_lineage_chat(self.database(), &pid, &cid, &tid)
                .map_err(bad_req)?
                .ok_or_else(|| {
                    bad_req("This turn cannot be forked right now; start or finish the chat first.")
                })?;
        let _forking = self.hold_sends(target_cid.as_str());
        let source = match sage_acp_store::fork_source(self.database(), &pid, &target_cid, &tid) {
            Ok(found) => found,
            Err(_) => {
                self.wake_session(&pid, &target_cid, &target_sid).await?;
                sage_acp_store::fork_source(self.database(), &pid, &target_cid, &tid).map_err(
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
        let created = {
            let _saving = self.lock_layout();
            let database = self.database();
            database
                .project_layout(project_id)
                .map_err(ForkChatError::Refused)
                .and_then(|layout| database.create_fork_chat(&layout, &source, &external))
        };
        match created {
            Ok(child_id) => {
                let _ = self.inner.acp.release_native_fork(&source, &external, true);
                if let Ok(child_cid) = SageChatId::parse(child_id.clone())
                    && let Ok(child_page) = self.inner.acp.load_chat_page(pid, child_cid, None)
                    && let Some(child_sid) = child_page.current_session_id
                {
                    let _ = self.settings().carry_chat_access(
                        source.session_id.as_str(),
                        child_sid.as_str(),
                        sage_core::time::now_millis(),
                    );
                }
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

    pub fn rewind_chat_to_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        restore_files: bool,
    ) -> AppResult<(Option<String>, Option<AcpChatPage>)> {
        self.block_on_tokio(self.rewind_chat_to_turn_async(
            project_id,
            chat_id,
            session_id,
            turn_id,
            restore_files,
        ))
    }

    pub async fn rewind_chat_to_turn_async(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        restore_files: bool,
    ) -> AppResult<(Option<String>, Option<AcpChatPage>)> {
        let pid = SageProjectId::parse(project_id).map_err(bad_req)?;
        let cid = SageChatId::parse(chat_id).map_err(bad_req)?;
        let sid = SageAgentSessionId::parse(session_id).map_err(bad_req)?;
        let tid = SageTurnId::parse(turn_id).map_err(bad_req)?;
        let page = self
            .inner
            .acp
            .load_chat_page(pid.clone(), cid.clone(), None)
            .map_err(bad_req)?;
        let summary = if restore_files || hot_epoch(&page, &sid).is_some() {
            let owner = self.wake_session(&pid, &cid, &sid).await?;
            self.inner
                .acp
                .rewind_conversation(&owner, tid, restore_files)
                .await
                .map_err(session_control_err)?
        } else {
            self.inner
                .acp
                .rewind_conversation_cold(&pid, &cid, &sid, tid)
                .map_err(session_control_err)?
        };
        self.emit(HostEvent::ProjectionChanged {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        });
        let refreshed = self.load_chat_page(project_id, chat_id).ok();
        Ok((summary.map(|s| s.as_str().to_owned()), refreshed))
    }
}
