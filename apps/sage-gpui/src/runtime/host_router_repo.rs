//! `HostId`-scoped repository state and GitHub pull-request queries on `BackendRuntime`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{GitOpRequest, GitOpResponse, HostRequest, HostResponse};
use sage_host_runtime::HostBackend as _;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::TransportConnector;
use sage_repo_state::{BranchHint, ForgeStatus, ProjectRepoSnapshot, RefreshReason};
use sage_workbench_store::{PullRequestRecord, RemoteHostRecord};
use tokio::sync::broadcast::error::RecvError;

use super::remote_hosts::transport::{ActiveRemoteSession, lock};
use super::{BackendRuntime, RuntimeEvent};

impl BackendRuntime {
    pub fn is_repo_refreshing(&self, host_id: HostId, project_id: &str) -> bool {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().is_refreshing(project_id),
            HostId::Remote(_) => false,
        }
    }

    pub fn refresh_repo_state(&self, host_id: HostId, project_id: &str, reason: RefreshReason) {
        if host_id.is_local() {
            self.inner.engine.repo_state().refresh(project_id, reason);
            return;
        }
        let rt = self.clone();
        let pid = project_id.to_owned();
        self.tokio_handle().spawn(async move {
            if let Ok(HostResponse::GitOp(GitOpResponse::Status(_))) = rt
                .call_host(
                    host_id,
                    HostRequest::GitOp(GitOpRequest::Status {
                        project_id: pid.clone(),
                    }),
                )
                .await
            {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::RepoStateChanged {
                        project_id: Some(pid),
                    },
                });
            }
        });
    }

    pub fn refresh_repo_state_if_changed(&self, host_id: HostId, project_id: &str) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .refresh_if_changed(project_id);
        }
    }

    pub fn watch_repo_project(
        &self,
        host_id: HostId,
        refresh_on_file_changes: bool,
        project_id: Option<&str>,
    ) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            repo_state.refresh_git_on_file_changes(refresh_on_file_changes);
            repo_state.watch_project(project_id);
        }
    }

    pub fn repo_state_snapshot(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Option<Arc<ProjectRepoSnapshot>> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().snapshot(project_id),
            HostId::Remote(_) => None,
        }
    }

    pub async fn fetch_remote_repo_status(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> AppResult<ProjectRepositoryStatus> {
        match self
            .call_host(
                host_id,
                HostRequest::GitOp(GitOpRequest::Status {
                    project_id: project_id.to_owned(),
                }),
            )
            .await?
        {
            HostResponse::GitOp(GitOpResponse::Status(status)) => Ok(status),
            _ => Err(AppError::InvalidRequest("unexpected GitOp::Status".into())),
        }
    }

    pub fn subscribe_branch_pull_requests(&self, host_id: HostId, project_id: Option<&str>) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .subscribe_branch_pull_requests(project_id);
        }
    }

    pub fn set_repo_window_focused(
        &self,
        host_id: HostId,
        focused: bool,
        project_id: Option<&str>,
    ) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            if focused {
                repo_state.window_focused(project_id);
            } else {
                repo_state.set_window_focused(false);
            }
        }
    }

    pub fn linked_pull_requests(&self, host_id: HostId) -> HashMap<String, Vec<PullRequestRecord>> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().linked_pull_requests(),
            HostId::Remote(_) => HashMap::new(),
        }
    }

    pub fn link_chat_pull_requests(&self, host_id: HostId, chat_id: &str, urls: &[String]) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .link_chat_pull_requests(chat_id, urls);
        }
    }

    pub fn refresh_chat_pull_requests(&self, host_id: HostId, chat_id: &str) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .refresh_chat_pull_requests(chat_id);
        }
    }

    pub fn branch_pull_requests(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Vec<PullRequestRecord> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .branch_pull_requests(project_id),
            HostId::Remote(_) => Vec::new(),
        }
    }

    pub fn branch_forge(&self, host_id: HostId, project_id: &str) -> Option<(String, ForgeStatus)> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().branch_forge(project_id),
            HostId::Remote(_) => None,
        }
    }

    pub fn forge_status(&self, host_id: HostId, host: &str) -> ForgeStatus {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().forge_status(host),
            HostId::Remote(_) => ForgeStatus::Unknown,
        }
    }

    pub fn is_finding_branch_pull_requests(&self, host_id: HostId, project_id: &str) -> bool {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .is_finding_branch_pull_requests(project_id),
            HostId::Remote(_) => false,
        }
    }

    pub fn branch_pull_requests_error(&self, host_id: HostId, project_id: &str) -> Option<String> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .branch_pull_requests_error(project_id),
            HostId::Remote(_) => None,
        }
    }

    pub fn refresh_branch_pull_requests(&self, host_id: HostId) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .refresh_branch_pull_requests();
        }
    }

    pub fn project_branch_hint(&self, host_id: HostId, project_id: &str) -> Option<BranchHint> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .project_branch_hint(project_id),
            HostId::Remote(_) => None,
        }
    }

    pub fn register_transport_notice_sink(&self) {
        super::remote_hosts::transport::register_transport_notice_sink(
            self.inner.runtime_events.clone(),
        );
    }

    pub async fn open_browser_socks_proxy_for_host(
        &self,
        host_id: HostInstanceId,
    ) -> Result<u16, String> {
        let entry = self.active_remote_by_instance(host_id)?;
        super::remote_hosts::transport::register_tunnel_session(
            &entry.ssh_master,
            self.inner.remote_hosts.client_id.clone(),
            &entry.session,
        );
        self.open_socks_proxy_for_host(host_id).await
    }

    #[doc(hidden)]
    pub async fn connect_test_remote_session(
        &self,
        rec: RemoteHostRecord,
        connector: Arc<dyn TransportConnector>,
    ) -> Result<HostInstanceId, String> {
        let expected = HostInstanceId::parse(&rec.host_id).ok();
        let cfg = SessionConfig {
            client_id: self.inner.remote_hosts.client_id.clone(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            expected_host_id: expected,
            auth_proof: None,
            ping_cohort: None,
        };
        let session = self
            .tokio_handle()
            .spawn(async move { RemoteHostSession::connect_once(connector, cfg).await })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let iid = session.host_instance_id();
        let mut rx = session.subscribe();
        let tx = self.inner.runtime_events.clone();
        let bridge = self
            .tokio_handle()
            .spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(seq_ev) => {
                            let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Remote(iid),
                                event: seq_ev.event,
                            }));
                        }
                        Err(RecvError::Lagged(_)) => {
                            let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Remote(iid),
                                event: HostEvent::Resync,
                            }));
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            })
            .abort_handle();
        let entry = Arc::new(ActiveRemoteSession {
            instance_id: iid,
            session,
            ssh_master: Arc::new(Mutex::new(None)),
            socks_proxy: tokio::sync::Mutex::new(None),
            event_bridge: Mutex::new(Some(bridge)),
        });
        lock(&self.inner.remote_hosts.sessions).insert(rec.host_id, Arc::clone(&entry));
        lock(&self.inner.remote_hosts.by_instance).insert(iid, entry);
        Ok(iid)
    }

    pub fn archive_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<String>> {
        match host_id {
            HostId::Local => self.inner.engine.archive_chat(project_id, chat_id),
            HostId::Remote(_) => decode_chat_ids(
                self.call_host_blocking(
                    host_id,
                    HostRequest::ArchiveChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )?,
                "ArchiveChat",
            ),
        }
    }

    pub async fn archive_chat_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<String>> {
        match host_id {
            HostId::Local => self.inner.engine.archive_chat(project_id, chat_id),
            HostId::Remote(_) => decode_chat_ids(
                self.call_host(
                    host_id,
                    HostRequest::ArchiveChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .await?,
                "ArchiveChat",
            ),
        }
    }

    pub fn restore_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host_blocking(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .map(|_| ()),
        }
    }

    pub async fn restore_chat_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .await
                .map(|_| ()),
        }
    }

    pub fn delete_archived_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<String>> {
        match host_id {
            HostId::Local => self.inner.engine.delete_archived_chat(project_id, chat_id),
            HostId::Remote(_) => decode_chat_ids(
                self.call_host_blocking(
                    host_id,
                    HostRequest::DeleteChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )?,
                "DeleteChat",
            ),
        }
    }
}

fn decode_chat_ids(resp: HostResponse, label: &str) -> AppResult<Vec<String>> {
    match resp {
        HostResponse::ChatIds { chat_ids } => Ok(chat_ids),
        _ => Err(AppError::InvalidRequest(format!("unexpected {label}"))),
    }
}
