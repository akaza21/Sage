//! `HostId`-scoped repository state and GitHub pull-request queries on `BackendRuntime`.

use std::collections::HashMap;
use std::sync::Arc;

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{GitOpRequest, GitOpResponse, HostRequest, HostResponse};
use sage_repo_state::{BranchHint, ForgeStatus, ProjectRepoSnapshot, RefreshReason};
use sage_workbench_store::PullRequestRecord;

use super::BackendRuntime;

impl BackendRuntime {
    pub fn is_repo_refreshing(&self, host_id: HostId, project_id: &str) -> bool {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().is_refreshing(project_id),
            HostId::Remote(iid) => {
                super::remote_hosts::transport::lock(&self.inner.remote_hosts.refreshing_repos)
                    .contains(&(iid, project_id.to_owned()))
            }
        }
    }

    pub fn store_remote_repo_snapshot(
        &self,
        iid: HostInstanceId,
        project_id: &str,
        status: ProjectRepositoryStatus,
    ) {
        let mut cache =
            super::remote_hosts::transport::lock(&self.inner.remote_hosts.repo_snapshots);
        let key = (iid, project_id.to_owned());
        let next_gen = cache
            .get(&key)
            .map_or(1, |s| s.generation.saturating_add(1));
        cache.insert(
            key,
            Arc::new(ProjectRepoSnapshot::from_status(
                project_id.to_owned(),
                next_gen,
                status,
            )),
        );
    }

    pub fn refresh_repo_state(&self, host_id: HostId, project_id: &str, reason: RefreshReason) {
        let HostId::Remote(iid) = host_id else {
            self.inner.engine.repo_state().refresh(project_id, reason);
            return;
        };
        let force_refresh = matches!(
            reason,
            RefreshReason::UserRefresh | RefreshReason::GitMutation | RefreshReason::WorkspaceEdit
        );
        self.fetch_remote_repo_state_async(host_id, iid, project_id, force_refresh);
    }

    pub fn fetch_remote_repo_state_cached(&self, host_id: HostId, project_id: &str) {
        let HostId::Remote(iid) = host_id else {
            return;
        };
        self.fetch_remote_repo_state_async(host_id, iid, project_id, false);
    }

    fn fetch_remote_repo_state_async(
        &self,
        host_id: HostId,
        iid: HostInstanceId,
        project_id: &str,
        refresh: bool,
    ) {
        let key = (iid, project_id.to_owned());
        {
            let mut refreshing =
                super::remote_hosts::transport::lock(&self.inner.remote_hosts.refreshing_repos);
            if !refreshing.insert(key.clone()) {
                return;
            }
        }
        let rt = self.clone();
        let pid = project_id.to_owned();
        self.tokio_handle().spawn(async move {
            let res = rt
                .call_host(
                    host_id,
                    HostRequest::GitOp(GitOpRequest::Status {
                        project_id: pid.clone(),
                        refresh,
                    }),
                )
                .await;
            super::remote_hosts::transport::lock(&rt.inner.remote_hosts.refreshing_repos)
                .remove(&(iid, pid.clone()));
            if let Ok(HostResponse::GitOp(GitOpResponse::Status(status))) = res {
                rt.store_remote_repo_snapshot(iid, &pid, status);
            }
            rt.emit(super::BackendEvent::RepoStateChanged {
                project_id: Some(pid),
            });
        });
    }

    pub fn refresh_repo_state_if_changed(&self, host_id: HostId, project_id: &str) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .refresh_if_changed(project_id);
        } else {
            self.refresh_repo_state(host_id, project_id, RefreshReason::ProjectActivated);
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
        } else if let Some(pid) = project_id {
            self.refresh_repo_state(host_id, pid, RefreshReason::ProjectActivated);
        }
    }

    pub fn repo_state_snapshot(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Option<Arc<ProjectRepoSnapshot>> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().snapshot(project_id),
            HostId::Remote(iid) => {
                super::remote_hosts::transport::lock(&self.inner.remote_hosts.repo_snapshots)
                    .get(&(iid, project_id.to_owned()))
                    .cloned()
            }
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
        } else if focused && let Some(pid) = project_id {
            self.refresh_repo_state(host_id, pid, RefreshReason::Focus);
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
        self.open_socks_proxy_for_host(host_id).await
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
