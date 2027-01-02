//! Pull requests of a project on another computer, found with the `gh` sign-in there.

use std::collections::HashMap;
use std::sync::Mutex;

use sage_core::sync::lock;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{GitOpRequest, PullRequestAction};
use sage_repo_state::{BranchPullRequestTotal, ForgeStatus, PullRequestsSnapshot};
use sage_workbench_store::PullRequestRecord;

use super::remote_answers::unreadable;
use super::{BackendEvent, BackendRuntime, read_error};

#[derive(Default)]
pub(super) struct RemotePullRequests(Mutex<Shown>);

#[derive(Default)]
struct Shown {
    on: Option<HostId>,
    project: Option<String>,
    is_window_away: bool,
    known: HashMap<HostInstanceId, Known>,
    to_ask: HashMap<HostInstanceId, Option<Vec<PullRequestAction>>>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Known {
    pull_requests: PullRequestsSnapshot,
    error: Option<String>,
}

impl BackendRuntime {
    pub fn subscribe_branch_pull_requests(&self, host_id: HostId, project_id: Option<&str>) {
        let (left, is_focused) = {
            let mut shown = lock(&self.inner.remote_pull_requests.0);
            shown.project = project_id.map(str::to_owned);
            let left = shown.on.replace(host_id).filter(|left| *left != host_id);
            (left, !shown.is_window_away)
        };
        if let Some(left) = left {
            self.show_branch_on(left, None, false);
        }
        self.show_branch_on(host_id, project_id, is_focused);
    }

    fn show_branch_on(&self, host_id: HostId, project_id: Option<&str>, is_focused: bool) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            repo_state.subscribe_branch_pull_requests(project_id);
            return;
        }
        let project_id = project_id.map(str::to_owned);
        let actions = [
            PullRequestAction::WindowFocus { is_focused },
            PullRequestAction::ShowBranch { project_id },
        ];
        self.ask_for_pull_requests(host_id, actions);
    }

    pub(super) fn note_window_focus(&self, host_id: HostId, is_focused: bool) {
        lock(&self.inner.remote_pull_requests.0).is_window_away = !is_focused;
        self.ask_for_pull_requests(host_id, [PullRequestAction::WindowFocus { is_focused }]);
    }

    pub fn reread_pull_requests(&self, host_id: HostId) {
        self.ask_for_pull_requests(host_id, []);
    }

    fn ask_for_pull_requests(
        &self,
        host_id: HostId,
        actions: impl IntoIterator<Item = PullRequestAction>,
    ) {
        let HostId::Remote(iid) = host_id else {
            return;
        };
        {
            let mut shown = lock(&self.inner.remote_pull_requests.0);
            let is_asking = shown.to_ask.contains_key(&iid);
            let waiting = shown.to_ask.entry(iid).or_default();
            waiting.get_or_insert_default().extend(actions);
            if is_asking {
                return;
            }
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            while let Some(actions) = rt.next_pull_request_question(iid) {
                let op = GitOpRequest::PullRequests { actions };
                let answer = rt.git_value_on_host::<PullRequestsSnapshot>(host_id, op);
                let answer = answer.await;
                let mut shown = lock(&rt.inner.remote_pull_requests.0);
                let known = shown.known.entry(iid).or_default();
                let before = known.clone();
                match answer {
                    Ok(pull_requests) => {
                        *known = Known {
                            pull_requests,
                            error: None,
                        };
                    }
                    Err(error) => known.error = Some(read_error(error)),
                }
                let is_new = *known != before;
                drop(shown);
                if is_new {
                    rt.emit(BackendEvent::RepoStateChanged { project_id: None });
                }
            }
        });
    }

    fn next_pull_request_question(&self, iid: HostInstanceId) -> Option<Vec<PullRequestAction>> {
        let mut shown = lock(&self.inner.remote_pull_requests.0);
        let next = shown.to_ask.get_mut(&iid).and_then(Option::take);
        if next.is_none() {
            shown.to_ask.remove(&iid);
        }
        next
    }

    fn known_pull_requests<T>(
        &self,
        iid: HostInstanceId,
        read: impl FnOnce(&Known) -> T,
    ) -> Option<T> {
        let shown = lock(&self.inner.remote_pull_requests.0);
        shown.known.get(&iid).map(read)
    }

    fn known_branch<T>(
        &self,
        iid: HostInstanceId,
        project_id: &str,
        read: impl FnOnce(&PullRequestsSnapshot) -> T,
    ) -> Option<T> {
        self.known_pull_requests(iid, |known| {
            let found = &known.pull_requests;
            (found.branch_project.as_deref() == Some(project_id)).then(|| read(found))
        })
        .flatten()
    }

    pub fn linked_pull_requests(&self, host_id: HostId) -> HashMap<String, Vec<PullRequestRecord>> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().linked_pull_requests(),
            HostId::Remote(iid) => self
                .known_pull_requests(iid, |known| known.pull_requests.linked())
                .unwrap_or_default(),
        }
    }

    pub fn link_chat_pull_requests(&self, host_id: HostId, chat_id: &str, urls: &[String]) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            repo_state.link_chat_pull_requests(chat_id, urls);
            return;
        }
        let link = PullRequestAction::LinkToChat {
            chat_id: chat_id.to_owned(),
            urls: urls.to_vec(),
        };
        self.ask_for_pull_requests(host_id, [link]);
    }

    pub fn refresh_chat_pull_requests(&self, host_id: HostId, chat_id: &str) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            repo_state.refresh_chat_pull_requests(chat_id);
            return;
        }
        let chat_id = chat_id.to_owned();
        self.ask_for_pull_requests(host_id, [PullRequestAction::AskForChat { chat_id }]);
    }

    pub fn branch_pull_requests(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Vec<PullRequestRecord> {
        match host_id {
            HostId::Local => {
                let repo_state = self.inner.engine.repo_state();
                repo_state.branch_pull_requests(project_id)
            }
            HostId::Remote(iid) => self
                .known_branch(iid, project_id, |found| found.branch.clone())
                .unwrap_or_default(),
        }
    }

    pub fn branch_pull_request_roots(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> HashMap<String, String> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .branch_pull_request_roots(project_id),
            HostId::Remote(iid) => self
                .known_branch(iid, project_id, |found| found.branch_roots.clone())
                .unwrap_or_default(),
        }
    }

    pub fn branch_pull_request_totals(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Vec<BranchPullRequestTotal> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .branch_pull_request_totals(project_id),
            HostId::Remote(iid) => self
                .known_branch(iid, project_id, |found| found.branch_totals.clone())
                .unwrap_or_default(),
        }
    }

    pub fn branch_forge(&self, host_id: HostId, project_id: &str) -> Option<(String, ForgeStatus)> {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().branch_forge(project_id),
            HostId::Remote(iid) => {
                self.known_branch(iid, project_id, |found| found.branch_forge.clone())?
            }
        }
    }

    pub fn forge_status(&self, host_id: HostId, host: &str) -> ForgeStatus {
        match host_id {
            HostId::Local => self.inner.engine.repo_state().forge_status(host),
            HostId::Remote(iid) => self
                .known_pull_requests(iid, |known| known.pull_requests.forges.get(host).copied())
                .flatten()
                .unwrap_or_default(),
        }
    }

    pub fn is_finding_branch_pull_requests(&self, host_id: HostId, project_id: &str) -> bool {
        let HostId::Remote(iid) = host_id else {
            let repo_state = self.inner.engine.repo_state();
            return repo_state.is_finding_branch_pull_requests(project_id);
        };
        self.known_branch(iid, project_id, |found| found.is_finding)
            .unwrap_or_else(|| {
                let shown = lock(&self.inner.remote_pull_requests.0);
                let is_wanted = shown.project.as_deref() == Some(project_id);
                is_wanted && shown.to_ask.contains_key(&iid)
            })
    }

    pub fn branch_pull_requests_error(&self, host_id: HostId, project_id: &str) -> Option<String> {
        let HostId::Remote(iid) = host_id else {
            let repo_state = self.inner.engine.repo_state();
            return repo_state.branch_pull_requests_error(project_id);
        };
        self.known_pull_requests(iid, |known| known.error.clone())
            .flatten()
            .or_else(|| self.known_branch(iid, project_id, |found| found.branch_error.clone())?)
    }

    pub fn refresh_branch_pull_requests(&self, host_id: HostId) {
        if host_id.is_local() {
            let repo_state = self.inner.engine.repo_state();
            repo_state.refresh_branch_pull_requests();
        }
        self.ask_for_pull_requests(host_id, [PullRequestAction::AskForBranch]);
    }

    /// Requests PR body previews strictly on detail demand (Surface Peek, `#1434`).
    pub fn ensure_pull_request_body_previews(&self, host_id: HostId, urls: &[String]) {
        if urls.is_empty() {
            return;
        }
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .ensure_pull_request_body_previews_for_urls(urls),
            HostId::Remote(iid) => {
                let supports = self
                    .remote_host_capabilities(iid)
                    .is_some_and(|c| c.pull_request_body_preview);
                if supports {
                    self.ask_for_pull_requests(
                        host_id,
                        [PullRequestAction::LoadBodyPreview {
                            urls: urls.to_vec(),
                        }],
                    );
                }
            }
        }
    }

    async fn git_value_on_host<T: serde::de::DeserializeOwned>(
        &self,
        host_id: HostId,
        op: GitOpRequest,
    ) -> sage_core::error::AppResult<T> {
        use sage_host_protocol::rpc::{GitOpResponse, HostRequest, HostResponse};
        match self.call_host(host_id, HostRequest::GitOp(op)).await? {
            HostResponse::GitOp(GitOpResponse::Value { json }) => {
                serde_json::from_value(json).map_err(unreadable)
            }
            _ => Err(unreadable("not a list of pull requests")),
        }
    }
}
