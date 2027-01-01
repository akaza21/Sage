//! Native chat fork, rewind, and cold session wake operations.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::Residency;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::AcpChatPage;
use sage_core::error::AppResult;
use sage_workbench_store::{ForkChatError, WorkbenchStore, create_fork_chat};

use crate::acp_fork_lineage::session_control_err as control_err;
use crate::acp_session::{ColdActivateError, ColdActivateRequest, invalid_request};
use crate::local_engine::LocalHostEngine;

const NOT_REOPENED: &str = "The forked conversation could not be reopened after restart.";
const NOT_FORKABLE: &str = "This turn cannot be forked right now; start or finish the chat first.";

fn hot_epoch(page: &AcpChatPage, session_id: &SageAgentSessionId) -> Option<RuntimeEpoch> {
    page.session(session_id)
        .filter(|s| s.residency == Residency::Hot)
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
        let page = self.fresh_page(project_id, chat_id)?;
        let sess = page
            .session(session_id)
            .ok_or_else(|| invalid_request("Session not found."))?;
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
            .ok_or_else(|| invalid_request("This session cannot be resumed right now."))?;
        let binding =
            BindingId::new("bindingId", sess.binding_id.as_str()).map_err(invalid_request)?;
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
        .map_err(|error| error.report(self, &binding))
    }

    pub(crate) async fn refork_unstarted_child_from_lineage(
        &self,
        project_id: &SageProjectId,
        child_chat_id: &SageChatId,
        child_session_id: &SageAgentSessionId,
    ) -> AppResult<SageAgentSessionId> {
        let lineage =
            sage_acp_store::fork_lineage_for_child(self.database(), project_id, child_chat_id)
                .map_err(invalid_request)?
                .ok_or_else(|| invalid_request(NOT_REOPENED))?;
        let wake_sid = sage_acp_store::resolve_fork_lineage_chat(
            self.database(),
            project_id,
            &lineage.parent_chat_id,
            &lineage.source_turn_id,
        )
        .ok()
        .flatten()
        .map(|(_, sid)| sid)
        .unwrap_or_else(|| lineage.source_session_id.clone());
        self.wake_session(project_id, &lineage.parent_chat_id, &wake_sid)
            .await?;
        let source = sage_acp_store::fork_source(
            self.database(),
            project_id,
            &lineage.parent_chat_id,
            &lineage.source_turn_id,
        )
        .map_err(|_| invalid_request(NOT_REOPENED))?;
        let fresh_ext = self
            .inner
            .acp
            .fork_native_session(&source)
            .map_err(|_| invalid_request(NOT_REOPENED))?;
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
            invalid_request(NOT_REOPENED)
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
        let rebound_sid = self
            .refork_unstarted_child_from_lineage(proj_id, chat_typed, session_id)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "lazy re-fork from lineage failed");
                invalid_request(REOPEN_ERR)
            })?;
        let refreshed = self
            .fresh_page(proj_id, chat_typed)
            .map_err(|_| invalid_request(REOPEN_ERR))?;
        let retry_epoch = refreshed
            .session(&rebound_sid)
            .and_then(|s| s.next_runtime_epoch.or(s.runtime_epoch))
            .ok_or_else(|| invalid_request(REOPEN_ERR))?;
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
            ColdActivateError::Session(err) if err.is_session_resume_failure() => {
                invalid_request(REOPEN_ERR)
            }
            error => error.report(self, binding),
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
        let pid = SageProjectId::parse(project_id).map_err(invalid_request)?;
        let cid = SageChatId::parse(chat_id).map_err(invalid_request)?;
        let tid = SageTurnId::parse(turn_id).map_err(invalid_request)?;
        let (target_cid, target_sid) =
            sage_acp_store::resolve_fork_lineage_chat(self.database(), &pid, &cid, &tid)
                .map_err(invalid_request)?
                .ok_or_else(|| invalid_request(NOT_FORKABLE))?;
        let _forking = self.hold_sends(target_cid.as_str());
        let fork_source = || sage_acp_store::fork_source(self.database(), &pid, &target_cid, &tid);
        let source = match fork_source() {
            Ok(found) => found,
            Err(_) => {
                self.wake_session(&pid, &target_cid, &target_sid).await?;
                fork_source().map_err(|_| invalid_request(NOT_FORKABLE))?
            }
        };
        let external = self
            .inner
            .acp
            .fork_native_session(&source)
            .map_err(invalid_request)?;
        let created = {
            let _saving = self.lock_layout();
            let database = self.database();
            database
                .project_layout(project_id)
                .map_err(ForkChatError::Refused)
                .and_then(|layout| create_fork_chat(database, &layout, &source, &external))
        };
        match created {
            Ok(child_id) => {
                let _ = self.inner.acp.release_native_fork(&source, &external, true);
                if let Ok(child_cid) = SageChatId::parse(child_id.clone())
                    && let Ok(child_page) = self.fresh_page(&pid, &child_cid)
                    && let Some(child_sid) = child_page.current_session_id
                {
                    let _ = self.settings().carry_chat_access(
                        source.owner.session_id.as_str(),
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
        let pid = SageProjectId::parse(project_id).map_err(invalid_request)?;
        let cid = SageChatId::parse(chat_id).map_err(invalid_request)?;
        let sid = SageAgentSessionId::parse(session_id).map_err(invalid_request)?;
        let tid = SageTurnId::parse(turn_id).map_err(invalid_request)?;
        let _rewinding = self.hold_sends(chat_id);
        let page = self.fresh_page(&pid, &cid)?;
        let head_sid = page.current_session_id.clone().unwrap_or(sid);
        let head_rewind = page
            .session(&head_sid)
            .map(|s| s.capabilities.rewind)
            .unwrap_or_default();
        let checkpoint_summary = if restore_files
            && let Ok(Some(cp)) =
                sage_acp_store::load_turn_checkpoint(self.database(), tid.as_str())
            && let Ok(ws) = self
                .workspace_for_root_raw(project_id, &cp.root_id)
                .or_else(|_| self.primary_workspace(project_id))
            && let Some(preview) = self
                .inner
                .acp
                .restore_checkpoint_files(&pid, &cid, &tid, &ws)
                .await
                .map_err(control_err)?
        {
            Some(sage_acp_service::checkpoint_rewind::restored_files_summary(
                &preview,
            ))
        } else {
            None
        };
        let native_files = restore_files && checkpoint_summary.is_none();
        let need_live = native_files
            || hot_epoch(&page, &head_sid).is_some()
            || (head_rewind.effects.conversation && !head_rewind.on_resume);
        let conv = if need_live {
            let owner = self.wake_session(&pid, &cid, &head_sid).await?;
            self.inner
                .acp
                .rewind_conversation(&owner, tid, native_files)
                .await
        } else {
            self.inner
                .acp
                .rewind_conversation_cold(&pid, &cid, &head_sid, tid)
        };
        let conv_summary = match conv {
            Ok(summary) => summary,
            Err(_) if checkpoint_summary.is_some() => {
                return Err(invalid_request(
                    "Files were restored, but the conversation was not rewound.",
                ));
            }
            Err(err) => return Err(control_err(err)),
        };
        let summary = checkpoint_summary.flatten().or(conv_summary);
        self.chat_changed(project_id, chat_id);
        let refreshed = self.load_chat_page(project_id, chat_id).ok();
        if let Some(new_sid) = refreshed
            .as_ref()
            .and_then(|p| p.current_session_id.as_ref())
            && new_sid != &head_sid
        {
            let _ = self.settings().carry_chat_access(
                head_sid.as_str(),
                new_sid.as_str(),
                sage_core::time::now_millis(),
            );
        }
        Ok((summary.map(|s| s.as_str().to_owned()), refreshed))
    }

    pub(crate) async fn rewind_chat_wire(
        &self,
        project_id: &str,
        chat_id: &str,
        target_turn_id: &str,
        restore_files: bool,
        message_id: Option<&str>,
    ) -> Result<sage_host_protocol::rpc::HostResponse, sage_host_protocol::rpc::HostRpcError> {
        let page = self
            .load_chat_page(project_id, chat_id)
            .map_err(crate::local_engine::map_app_error)?;
        let sid = page
            .current_session_id
            .as_ref()
            .map(|s| s.as_str().to_owned())
            .ok_or_else(|| sage_host_protocol::rpc::HostRpcError::NotFound {
                message: "chat has no active session to rewind".into(),
            })?;
        let turn_sid = page
            .turns
            .as_slice()
            .iter()
            .find(|t| t.id.as_str() == target_turn_id)
            .map_or(sid.as_str(), |t| t.session_id.as_str());
        let access_mode = self.turn_access(turn_sid, target_turn_id).ok().flatten();
        let pictures = message_id
            .and_then(|mid| self.pictures_sent_with_message(turn_sid, mid).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(mt, bytes)| sage_host_protocol::rpc::WireRewoundPicture {
                media_type: mt.as_str().to_owned(),
                bytes,
            })
            .collect();
        let (summary, _) = self
            .rewind_chat_to_turn_async(project_id, chat_id, &sid, target_turn_id, restore_files)
            .await
            .map_err(crate::local_engine::map_app_error)?;
        Ok(sage_host_protocol::rpc::HostResponse::ChatRewound {
            summary,
            access_mode,
            pictures,
        })
    }
}
