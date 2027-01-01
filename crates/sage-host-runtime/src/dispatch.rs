//! Typed `HostRequest` -> `HostResponse` dispatch entrypoint.

use std::collections::HashSet;
use std::sync::Arc;

use sage_core::perf_trace::TraceStage;
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_repo_state::RefreshReason;

use crate::dispatch_trace::RpcStageTimer;
use crate::dispatch_workspace::SearchCancelOnDrop;
use crate::git_wire::{CloneAbortGuard, handle_git_op};
use crate::git_wire_repository::invalid;
use crate::list_dir::expand_remote_path;
use crate::local_engine::{LocalHostEngine, map_app_error};

impl LocalHostEngine {
    pub async fn dispatch(
        self: &Arc<Self>,
        client_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, HostRpcError> {
        if self.runs_in_app() && self.guest.is_none() {
            let engine = Arc::new(self.acting_for(client_id));
            return Box::pin(engine.dispatch(client_id, req)).await;
        }
        match req {
            HostRequest::ReadChanges { read, since } => {
                self.read_changes(client_id, *read, since).await
            }
            HostRequest::Bootstrap => {
                let timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let snap = self.bootstrap().map_err(map_app_error)?;
                timer.finish(0);
                Ok(HostResponse::Bootstrap(Box::new(snap)))
            }
            HostRequest::ResyncSnapshot {
                active_project_id,
                visible_chat_ids,
            } => {
                let timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let snap = self
                    .build_resync_snapshot(active_project_id, visible_chat_ids)
                    .await?;
                timer.finish(0);
                Ok(HostResponse::ResyncSnapshot(Box::new(snap)))
            }
            HostRequest::LoadChatPage {
                project_id,
                chat_id,
                cursor,
            } => {
                let read_timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let page = self
                    .load_chat_page_with_cursor(&project_id, &chat_id, cursor)
                    .map_err(map_app_error)?;
                read_timer.finish(0);
                let proj_timer = RpcStageTimer::start(TraceStage::Projection);
                let wire = self.chat_page_on_wire(&page)?;
                proj_timer.finish(0);
                Ok(HostResponse::ChatPage(wire))
            }
            HostRequest::LoadThreadMembers {
                project_id,
                thread_ids,
            } => {
                let timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let resp = self.handle_load_thread_members(project_id, thread_ids);
                timer.finish(0);
                resp
            }
            HostRequest::ListThreads {
                only,
                cursor,
                limit,
                archived,
            } => {
                let timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let resp = self.handle_list_threads(only, cursor, limit, archived);
                timer.finish(0);
                resp
            }
            HostRequest::LoadThreadMembersBatch { projects } => {
                let timer = RpcStageTimer::start(TraceStage::SqliteRead);
                let resp = self.handle_load_thread_members_batch(projects);
                timer.finish(0);
                resp
            }
            HostRequest::SetMaxAccessMode { max_access_mode } => {
                self.limit_access_of(client_id, max_access_mode);
                Ok(HostResponse::Ack)
            }
            HostRequest::CreateProject { folder } => {
                let path = expand_remote_path(folder.as_str())?;
                let snap = self.create_project(&path).map_err(map_app_error)?;
                if let Some(ref p) = snap.project {
                    self.repo_state().watch_project(Some(&p.id));
                    self.repo_state()
                        .refresh(&p.id, RefreshReason::ProjectActivated);
                }
                Ok(HostResponse::Bootstrap(Box::new(snap)))
            }
            HostRequest::SwitchProject { target_project_id } => {
                let snap = self
                    .switch_project(&target_project_id)
                    .map_err(map_app_error)?;
                if let Some(ref p) = snap.project {
                    self.repo_state().watch_project(Some(&p.id));
                    self.repo_state()
                        .refresh(&p.id, RefreshReason::ProjectActivated);
                }
                Ok(HostResponse::Bootstrap(Box::new(snap)))
            }
            HostRequest::AddProjectRoot { project_id, folder } => {
                let path = expand_remote_path(folder.as_str())?;
                let summary = self
                    .add_project_root(&project_id, &path)
                    .map_err(map_app_error)?;
                Ok(HostResponse::ProjectSummary(summary))
            }
            HostRequest::CreateChat {
                project_id,
                main_chat_id,
            } => {
                let chat_id = match (project_id.as_deref(), main_chat_id.as_deref()) {
                    (Some(pid), Some(main)) => self.create_side_thread(pid, main),
                    (Some(pid), None) => self.create_chat(pid),
                    (None, _) => self.create_private_chat(),
                }
                .map_err(map_app_error)?;
                Ok(HostResponse::ChatId { chat_id })
            }
            HostRequest::MoveChat {
                project_id,
                chat_id,
                target_project_id,
            } => {
                self.move_chat(&project_id, &target_project_id, &chat_id)
                    .map_err(map_app_error)?;
                Ok(HostResponse::Ack)
            }
            HostRequest::ArchiveChat {
                project_id,
                chat_id,
            } => {
                let chat_ids = self
                    .archive_chat(&project_id, &chat_id)
                    .map_err(map_app_error)?;
                Ok(HostResponse::ChatIds { chat_ids })
            }
            HostRequest::RestoreChat {
                project_id,
                chat_id,
            } => {
                self.restore_chat(&project_id, &chat_id)
                    .map_err(map_app_error)?;
                Ok(HostResponse::Ack)
            }
            HostRequest::RemoveProject { project_id } => {
                let engine = Arc::clone(self);
                let removing = self
                    .tokio_handle()
                    .spawn_blocking(move || engine.remove_project(&project_id));
                let outcome = removing
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("removing the project failed: {e}"),
                    })?
                    .map_err(map_app_error)?;
                Ok(HostResponse::ProjectRemoved {
                    deleted_chat_ids: outcome.deleted,
                    refusal: outcome.refusal.map(|refusal| refusal.public_message()),
                })
            }
            HostRequest::DeleteChat {
                project_id,
                chat_id,
            } => {
                let chat_ids = self
                    .delete_archived_chat_async(&project_id, &chat_id)
                    .await
                    .map_err(map_app_error)?;
                Ok(HostResponse::ChatIds { chat_ids })
            }
            req @ (HostRequest::SendPrompt { .. }
            | HostRequest::SteerTurn { .. }
            | HostRequest::CancelTurn { .. }
            | HostRequest::ForkChat { .. }
            | HostRequest::RewindChat { .. }
            | HostRequest::ListOpenRequests
            | HostRequest::ResolvePermission { .. }
            | HostRequest::ResolveBrowserPermission { .. }
            | HostRequest::BrowserMcpReply { .. }
            | HostRequest::BrowserTabSync { .. }) => {
                if let HostRequest::SendPrompt {
                    staged_attachment_ids,
                    ..
                }
                | HostRequest::SteerTurn {
                    staged_attachment_ids,
                    ..
                } = &req
                {
                    self.verify_staged_attachment_owner(client_id, staged_attachment_ids)?;
                }
                self.handle_acp_wire(client_id, req).await
            }
            HostRequest::SetShownChats { chat_ids } => {
                self.inner
                    .remote_browser
                    .note_client_activity(client_id, None);
                let shown_set: HashSet<String> = chat_ids.iter().cloned().collect();
                self.inner
                    .kept_reads
                    .retain_shown_chats(client_id, &shown_set);
                self.set_client_shown_chats(client_id, chat_ids);
                Ok(HostResponse::Ack)
            }
            HostRequest::ListDelegatedSubthreads {
                project_id,
                parent_chat_id,
            } => {
                let items = self
                    .load_delegated_subthreads(&project_id, &parent_chat_id)
                    .map_err(map_app_error)?;
                let items_json = items.into_iter().map(serde_json::to_value);
                let items_json = items_json.collect::<Result<_, _>>().map_err(invalid)?;
                Ok(HostResponse::Subthreads { items_json })
            }
            HostRequest::ApproveSubthread {
                project_id,
                subthread_id,
                allow_for_chat,
            } => {
                let parent_chat_id = self.parent_of_subthread(&project_id, &subthread_id)?;
                self.approve_delegated_spawn_async(
                    project_id,
                    parent_chat_id,
                    subthread_id,
                    allow_for_chat,
                );
                Ok(HostResponse::Ack)
            }
            HostRequest::DeclineSubthread {
                project_id,
                subthread_id,
            } => {
                let parent_chat_id = self.parent_of_subthread(&project_id, &subthread_id)?;
                self.decline_delegated_spawn_async(project_id, parent_chat_id, subthread_id);
                Ok(HostResponse::Ack)
            }
            HostRequest::CancelSubthread {
                project_id,
                subthread_id,
            } => {
                let parent_chat_id = self.parent_of_subthread(&project_id, &subthread_id)?;
                self.cancel_delegated_subthread_async(project_id, parent_chat_id, subthread_id);
                Ok(HostResponse::Ack)
            }
            HostRequest::ArtifactOp(op) => {
                Ok(HostResponse::ArtifactOp(self.handle_artifact_op(op)?))
            }
            HostRequest::DiscoverHarnesses { refresh } => {
                if refresh {
                    self.spawn_refresh_harnesses_and_caches();
                } else {
                    self.spawn_harness_discovery();
                }
                Ok(HostResponse::Harnesses(self.harness_definitions()))
            }
            HostRequest::ListModels { harness_id } => {
                self.set_preferred_harness_id(Some(harness_id.clone()));
                Ok(HostResponse::Models(self.models_for_harness(&harness_id)))
            }
            HostRequest::SlashCatalog {
                project_id,
                chat_id,
                session_id,
                runtime_epoch,
                harness_id,
            } => Ok(HostResponse::SlashCatalog(self.slash_catalog_wire(
                project_id.as_deref(),
                chat_id.as_deref(),
                session_id.as_deref(),
                runtime_epoch,
                &harness_id,
            ))),
            HostRequest::ProbeQuota { harness_id } => {
                let trigger = match harness_id {
                    Some(id) => sage_acp_service::QuotaProbeTrigger::OnDemand { harness_id: id },
                    None => sage_acp_service::QuotaProbeTrigger::ManualRefresh,
                };
                self.spawn_quota_probe_with_trigger(trigger);
                Ok(HostResponse::Ack)
            }
            HostRequest::WorkspaceOp(op) => {
                let mut cancel_guard = SearchCancelOnDrop::for_request(&op);
                let search_control = cancel_guard.control();
                let (engine, client_id) = (Arc::clone(self), client_id.to_owned());
                let resp = self
                    .tokio_handle()
                    .spawn_blocking(move || {
                        engine.handle_workspace_op(&client_id, op, search_control)
                    })
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("workspace task failed: {e}"),
                    })??;
                cancel_guard.disarm();
                Ok(HostResponse::WorkspaceOp(resp))
            }
            HostRequest::GitOp(op) => {
                let mut abort_guard = CloneAbortGuard::for_request(Arc::clone(self), &op);
                let engine = Arc::clone(self);
                let resp = self
                    .tokio_handle()
                    .spawn_blocking(move || handle_git_op(&engine, op))
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("git task failed: {e}"),
                    })??;
                abort_guard.disarm();
                Ok(HostResponse::GitOp(resp))
            }
            HostRequest::TerminalOp(op) => {
                Ok(HostResponse::TerminalOp(self.handle_terminal_op(op).await?))
            }
            HostRequest::SessionOp(op) => {
                let (engine, client_id) = (Arc::clone(self), client_id.to_owned());
                let resp = self
                    .tokio_handle()
                    .spawn_blocking(move || engine.handle_session_op(&client_id, op))
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("session task failed: {e}"),
                    })??;
                Ok(HostResponse::SessionOp(resp))
            }
            HostRequest::ListDevPorts => Ok(HostResponse::DevPorts(self.list_dev_ports().await)),
            HostRequest::OpenTunnel { .. } | HostRequest::CloseTunnel { .. } => {
                Err(HostRpcError::Unsupported {
                    message: "tunnel operations are handled by the transport daemon".into(),
                })
            }
            HostRequest::StagePromptAttachment {
                upload_id,
                chunk_index,
                total_chunks,
                media_type,
                data,
            } => self.handle_stage_prompt_attachment(
                client_id,
                upload_id,
                chunk_index,
                total_chunks,
                media_type,
                data,
            ),
            HostRequest::HostStatus => Ok(HostResponse::HostStatus(self.status_snapshot(0))),
            HostRequest::GracefulStop { .. } => Err(HostRpcError::Unsupported {
                message: "GracefulStop is handled by the daemon supervisor".into(),
            }),
        }
    }
}
