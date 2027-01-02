//! `HostId`-scoped repository state, coalesced remote refresh (`#1432`), and archive operations.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{
    GitOpRequest, GitOpResponse, HostRequest, HostResponse, RepositoryOp,
};
use sage_repo_state::{BranchHint, ProjectRepoSnapshot, RefreshReason};

use super::BackendRuntime;
use super::remote_hosts::transport::lock;

impl BackendRuntime {
    pub fn is_repo_refreshing(&self, host_id: HostId, project_id: &str) -> bool {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().is_refreshing(project_id),
            HostId::Remote(iid) => lock(&self.inner.remote_hosts.refreshing_repos)
                .contains_key(&(iid, project_id.to_owned())),
        }
    }

    pub fn store_remote_repo_snapshot(
        &self,
        iid: HostInstanceId,
        project_id: &str,
        status: ProjectRepositoryStatus,
    ) -> u64 {
        let mut cache = lock(&self.inner.remote_hosts.repo_snapshots);
        let next_gen = (self.inner.remote_hosts.repo_generation).fetch_add(1, Ordering::Relaxed);
        cache.insert(
            (iid, project_id.to_owned()),
            Arc::new(ProjectRepoSnapshot::from_status(
                project_id.to_owned(),
                next_gen,
                status,
            )),
        );
        self.shared_diff_cache()
            .invalidate_project(HostId::Remote(iid), project_id);
        next_gen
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

    /// Coalesces overlapping remote repository refreshes so mid-flight arrivals schedule at most
    /// ONE follow-up RPC instead of dropping updates (`#1432`).
    fn fetch_remote_repo_state_async(
        &self,
        host_id: HostId,
        iid: HostInstanceId,
        project_id: &str,
        refresh: bool,
    ) {
        let key = (iid, project_id.to_owned());
        {
            let mut refreshing = lock(&self.inner.remote_hosts.refreshing_repos);
            if let Some(follow_up) = refreshing.get_mut(&key) {
                *follow_up = Some(follow_up.unwrap_or(false) || refresh);
                return;
            }
            refreshing.insert(key.clone(), None);
        }
        let rt = self.clone();
        let pid = project_id.to_owned();
        self.tokio_handle().spawn(async move {
            let mut next_refresh = refresh;
            loop {
                let res = rt
                    .call_host(
                        host_id,
                        HostRequest::GitOp(GitOpRequest::Status {
                            project_id: pid.clone(),
                            refresh: next_refresh,
                        }),
                    )
                    .await;
                if let Ok(HostResponse::GitOp(GitOpResponse::Status(status))) = res {
                    rt.store_remote_repo_snapshot(iid, &pid, status);
                }
                rt.emit(super::BackendEvent::RepoStateChanged {
                    project_id: Some(pid.clone()),
                });
                let follow_up = {
                    let mut refreshing = lock(&rt.inner.remote_hosts.refreshing_repos);
                    match refreshing.get_mut(&key).and_then(Option::take) {
                        Some(force) => Some(force),
                        None => {
                            refreshing.remove(&key);
                            None
                        }
                    }
                };
                match follow_up {
                    Some(force) => next_refresh = force,
                    None => break,
                }
            }
        });
    }

    pub fn refresh_repo_state_if_changed(&self, host_id: HostId, project_id: &str) {
        if host_id.is_local() {
            self.inner
                .engine
                .repo_state()
                .refresh_if_changed(project_id);
        } else {
            let (rt, pid) = (self.clone(), project_id.to_owned());
            self.tokio_handle().spawn(async move {
                let _ = rt
                    .call_host(
                        host_id,
                        HostRequest::GitOp(GitOpRequest::RefreshIfChanged { project_id: pid }),
                    )
                    .await;
            });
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
        } else {
            self.inner.engine.repo_state().watch_project(None);
            let (rt, pid) = (self.clone(), project_id.map(str::to_owned));
            self.tokio_handle().spawn(async move {
                let _ = rt
                    .call_host(
                        host_id,
                        HostRequest::GitOp(GitOpRequest::WatchProject {
                            project_id: pid,
                            refresh_on_file_changes,
                        }),
                    )
                    .await;
            });
            if let Some(pid) = project_id
                && self.repo_state_snapshot(host_id, pid).is_none()
            {
                self.fetch_remote_repo_state_cached(host_id, pid);
            }
        }
    }

    pub fn repo_state_snapshot(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Option<Arc<ProjectRepoSnapshot>> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().snapshot(project_id),
            HostId::Remote(iid) => lock(&self.inner.remote_hosts.repo_snapshots)
                .get(&(iid, project_id.to_owned()))
                .cloned(),
        }
    }

    /// Stamps that change with the branches and commits, and with the stashes, of a project.
    pub fn repo_stamps(&self, project_id: &str) -> Option<(u64, u64)> {
        let host_id = self.host_for_project(project_id);
        let snapshot = self.repo_state_snapshot(host_id, project_id)?;
        if host_id.is_remote() {
            return Some((snapshot.generation, snapshot.generation));
        }
        let repo_state = self.inner.engine.repo_state();
        repo_state
            .ref_stamp(project_id)
            .zip(repo_state.stash_stamp(project_id))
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
            self.refresh_repo_state_if_changed(host_id, pid);
        }
        self.note_window_focus(host_id, focused);
    }

    pub fn project_branch_hint(&self, host_id: HostId, project_id: &str) -> Option<BranchHint> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .project_branch_hint(project_id),
            HostId::Remote(_) => self
                .remote_repository(host_id, project_id, "", RepositoryOp::BranchHint)
                .ok()?,
        }
    }

    pub fn register_transport_notice_sink(&self) {
        super::remote_hosts::transport::register_transport_notice_sink(
            self.inner.runtime_events.clone(),
        );
    }

    pub(crate) async fn open_browser_socks_proxy_for_host(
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
