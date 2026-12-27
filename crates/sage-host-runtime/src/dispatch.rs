//! Typed `HostRequest` -> `HostResponse` dispatch entrypoint.

use std::sync::{Arc, PoisonError};

use sage_acp_protocol::contract::SageProjectId;
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, HostStatusResponse, WireThreadMember, WireTurnStatus,
};
use sage_repo_state::RefreshReason;

use crate::dispatch_workspace::expand_remote_path;
use crate::git_wire::{CloneAbortGuard, handle_git_op};
use crate::local_engine::{LocalHostEngine, map_app_error};

impl LocalHostEngine {
    pub async fn dispatch(
        self: &Arc<Self>,
        client_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, HostRpcError> {
        match req {
            HostRequest::Bootstrap => {
                let snap = self.bootstrap().map_err(map_app_error)?;
                Ok(HostResponse::Bootstrap(Box::new(snap)))
            }
            HostRequest::ResyncSnapshot {
                active_project_id,
                visible_chat_ids,
            } => {
                let snap = self
                    .build_resync_snapshot(active_project_id, visible_chat_ids)
                    .await?;
                Ok(HostResponse::ResyncSnapshot(Box::new(snap)))
            }
            HostRequest::LoadChatPage {
                project_id,
                chat_id,
                cursor,
            } => {
                let page = self
                    .load_chat_page_with_cursor(&project_id, &chat_id, cursor)
                    .map_err(map_app_error)?;
                Ok(HostResponse::ChatPage(self.chat_page_on_wire(&page)?))
            }
            HostRequest::LoadThreadMembers {
                project_id,
                thread_ids,
            } => {
                let pid =
                    SageProjectId::parse(project_id).map_err(|e| HostRpcError::InvalidRequest {
                        message: e.to_string(),
                    })?;
                let ids: Vec<&str> = thread_ids.iter().take(128).map(String::as_str).collect();
                if ids.is_empty() {
                    return Ok(HostResponse::ThreadMembers(Vec::new()));
                }
                let members = sage_acp_store::load_thread_members(self.database(), &pid, &ids)
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: e.to_string(),
                    })?;
                let wire = members
                    .into_iter()
                    .map(|m| WireThreadMember {
                        project_id: m.status.project_id,
                        chat_id: m.status.chat_id,
                        title: m.status.title.as_str().to_owned(),
                        thread_id: m.thread_id,
                        parent_chat_id: m.parent_chat_id,
                        subagent: m.subagent,
                        created_at: m.created_at,
                        lifecycle: m.lifecycle,
                        wait_reason: m.wait_reason,
                        latest_turn: m.status.latest_turn.map(|t| WireTurnStatus {
                            state: t.state,
                            updated_at: t.updated_at,
                            created_at: t.created_at,
                            terminal_at: t.terminal_at,
                            sign_in: t.sign_in,
                            background: t.background,
                            interrupted_on_close: t.interrupted_on_close,
                            terminal_reason: t.terminal_reason,
                        }),
                    })
                    .collect();
                Ok(HostResponse::ThreadMembers(wire))
            }
            HostRequest::SetMaxAccessMode { max_access_mode } => {
                self.set_max_access_mode(max_access_mode);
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
                match outcome.refusal {
                    Some(refusal) => Err(map_app_error(refusal)),
                    None => Ok(HostResponse::ChatIds {
                        chat_ids: outcome.deleted,
                    }),
                }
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
            | HostRequest::BrowserTabSync { .. }) => self.handle_acp_wire(client_id, req).await,
            HostRequest::SetShownChats { chat_ids } => {
                self.inner
                    .remote_browser
                    .note_client_activity(client_id, None);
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
                let mut items_json = Vec::with_capacity(items.len());
                for item in items {
                    items_json.push(serde_json::to_value(item).map_err(|e| {
                        HostRpcError::InvalidRequest {
                            message: e.to_string(),
                        }
                    })?);
                }
                Ok(HostResponse::Subthreads { items_json })
            }
            HostRequest::ApproveSubthread {
                project_id,
                subthread_id,
                allow_for_chat,
            } => {
                let parent_chat_id = sage_workbench_store::get_delegated_subthread(
                    self.database(),
                    &project_id,
                    &subthread_id,
                )
                .map_err(|e| HostRpcError::InvalidRequest {
                    message: e.to_string(),
                })?
                .ok_or_else(|| HostRpcError::NotFound {
                    message: "delegated subthread not found".into(),
                })?
                .parent_chat_id;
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
                let parent_chat_id = sage_workbench_store::get_delegated_subthread(
                    self.database(),
                    &project_id,
                    &subthread_id,
                )
                .map_err(|e| HostRpcError::InvalidRequest {
                    message: e.to_string(),
                })?
                .ok_or_else(|| HostRpcError::NotFound {
                    message: "delegated subthread not found".into(),
                })?
                .parent_chat_id;
                self.decline_delegated_spawn_async(project_id, parent_chat_id, subthread_id);
                Ok(HostResponse::Ack)
            }
            HostRequest::CancelSubthread {
                project_id,
                subthread_id,
            } => {
                let parent_chat_id = sage_workbench_store::get_delegated_subthread(
                    self.database(),
                    &project_id,
                    &subthread_id,
                )
                .map_err(|e| HostRpcError::InvalidRequest {
                    message: e.to_string(),
                })?
                .ok_or_else(|| HostRpcError::NotFound {
                    message: "delegated subthread not found".into(),
                })?
                .parent_chat_id;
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
                let engine = Arc::clone(self);
                let resp = self
                    .tokio_handle()
                    .spawn_blocking(move || engine.handle_workspace_op(op))
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("workspace task failed: {e}"),
                    })??;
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
                let engine = Arc::clone(self);
                let resp = self
                    .tokio_handle()
                    .spawn_blocking(move || engine.handle_session_op(op))
                    .await
                    .map_err(|e| HostRpcError::InvalidRequest {
                        message: format!("session task failed: {e}"),
                    })??;
                Ok(HostResponse::SessionOp(resp))
            }
            HostRequest::ListDevPorts => Ok(HostResponse::DevPorts(
                crate::port_probe::list_dev_ports().await,
            )),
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
            } => {
                let root = self
                    .database()
                    .image_artifact_root()
                    .map_err(map_app_error)?;
                let complete = self
                    .inner
                    .staged_uploads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .stage_chunk(
                        root,
                        upload_id.clone(),
                        chunk_index,
                        total_chunks,
                        &media_type,
                        data,
                    )?;
                Ok(HostResponse::AttachmentStaged {
                    upload_id,
                    complete,
                })
            }
            HostRequest::HostStatus => Ok(HostResponse::HostStatus(self.status_snapshot(0))),
            HostRequest::GracefulStop { .. } => Err(HostRpcError::Unsupported {
                message: "GracefulStop is handled by the daemon supervisor".into(),
            }),
        }
    }

    pub fn status_snapshot(&self, connected_clients: u32) -> HostStatusResponse {
        HostStatusResponse {
            host_id: self.host_instance_id(),
            host_name: self.host_name(),
            os: current_os_kind(),
            arch: current_arch(),
            host_version: env!("CARGO_PKG_VERSION").to_owned(),
            daemon_pid: std::process::id(),
            server_kind: self.server_kind(),
            connected_clients,
            active_turns: self.active_turn_count(),
            active_ptys: self.active_pty_count(),
            uptime_secs: self.uptime_secs(),
            idle_exit_secs: self.idle_exit_secs(),
        }
    }
}

pub fn current_os_kind() -> sage_host_protocol::id::RemoteOsKind {
    if cfg!(target_os = "windows") {
        sage_host_protocol::id::RemoteOsKind::Windows
    } else if cfg!(target_os = "macos") {
        sage_host_protocol::id::RemoteOsKind::MacOs
    } else {
        sage_host_protocol::id::RemoteOsKind::Linux
    }
}

pub fn current_arch() -> sage_host_protocol::id::RemoteArch {
    if cfg!(target_arch = "aarch64") {
        sage_host_protocol::id::RemoteArch::Aarch64
    } else {
        sage_host_protocol::id::RemoteArch::X86_64
    }
}
