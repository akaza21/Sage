//! Bridges the shared `RepoStateService` into `WorkbenchState`: the active
//! project's Git snapshot (adopted under a monotone generation guard) and the
//! in-memory pull-request links. No Git process and no SQLite read runs here.

use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_repo_state::{RefreshReason, parse_pr_url};
use sage_workbench_store::PullRequestRecord;

use super::{EditorRailTab, WorkbenchState};

/// At most this many pull-request URLs are collected from one chat page scan
/// (matching `sage-repo-state`'s per-chat link cap so existing links never starve new ones).
const MAX_PR_URLS_PER_SCAN: usize = 64;

/// Canonical GitHub pull-request URLs (`https://<host>/owner/repo/pull/N`)
/// mentioned in a chat page's prompts and replies, newest-turn-first (matching
/// `AcpChatPage.turns`), first-seen within each turn, deduped.
pub fn extract_github_pr_urls(page: &sage_acp_store::AcpChatPage) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for turn in page.turns.as_slice() {
        for item in turn.items.as_slice() {
            let text = match &item.content {
                sage_acp_store::ItemContent::Text { text, .. }
                | sage_acp_store::ItemContent::UserPrompt { text } => text.as_str(),
                _ => continue,
            };
            for token in text.split_whitespace() {
                let clean = token.trim_matches(|c: char| "()[]<>\"'.,;".contains(c));
                if !clean.contains("/pull/") {
                    continue;
                }
                let Some(url) = parse_pr_url(clean).map(|key| key.url()) else {
                    continue;
                };
                if !urls.contains(&url) {
                    urls.push(url);
                    if urls.len() >= MAX_PR_URLS_PER_SCAN {
                        return urls;
                    }
                }
            }
        }
    }
    urls
}

impl WorkbenchState {
    pub(crate) fn active_repo_project(&self) -> Option<String> {
        if self.is_active_project_private() {
            return None;
        }
        self.active_project.as_ref().map(|p| p.id.clone())
    }

    /// True while the active project's shared status run is queued or running.
    pub(crate) fn is_git_auto_refreshing(&self) -> bool {
        let host_id = self.active_host_id();
        self.active_repo_project()
            .is_some_and(|pid| self.runtime.is_repo_refreshing(host_id, &pid))
    }

    pub(crate) fn lacks_git_status(&self) -> bool {
        let host_id = self.active_host_id();
        self.active_repo_project().is_some_and(|project| {
            self.runtime
                .repo_state_snapshot(host_id, &project)
                .is_none()
        })
    }

    /// Asks the shared service for a fresh snapshot of `project_id`.
    pub(crate) fn refresh_repo_state(&self, project_id: &str, reason: RefreshReason) {
        if !self.is_project_private(project_id) {
            self.runtime
                .refresh_repo_state(self.active_host_id(), project_id, reason);
        }
    }

    pub(crate) fn refreshes_git_itself(&self) -> bool {
        self.is_editor_option_on("git.autoRefresh")
    }

    pub(crate) fn watch_repo_changes(&self) {
        self.runtime.watch_repo_project(
            self.active_host_id(),
            self.refreshes_git_itself(),
            self.active_repo_project().as_deref(),
        );
    }

    /// The active project changed: adopt its cached snapshot (or none), ask for
    /// a fresh one, and move the single workspace watch onto it.
    pub(crate) fn activate_repo_state(&mut self) {
        let host_id = self.active_host_id();
        let project = self.active_repo_project();
        self.load_editor_settings();
        self.watch_repo_changes();
        let cached = project
            .as_deref()
            .and_then(|pid| self.runtime.repo_state_snapshot(host_id, pid));
        self.async_refresh.repo_project = project.clone();
        self.async_refresh.repo_generation = cached.as_ref().map_or(0, |snap| snap.generation);
        self.repositories = cached.map_or_else(empty_repo_status, |snap| snap.status.clone());
        self.git_revision = self.git_revision.wrapping_add(1);
        if let Some(pid) = project {
            self.runtime
                .refresh_repo_state(host_id, &pid, RefreshReason::ProjectActivated);
        }
        self.sync_branch_pull_requests();
    }

    pub(crate) fn shows_pull_request_view(&self) -> bool {
        self.window_mode == WorkbenchWindowMode::Editor
            && self.editor_rail_tab == EditorRailTab::PullRequest
            && !self.sidebar_collapsed
    }

    pub(crate) fn shows_branch_pull_requests(&self) -> bool {
        (self.window_mode == WorkbenchWindowMode::Agent && self.overview_open)
            || self.shows_pull_request_view()
    }

    /// Current-branch pull requests are queried only while Agent Overview or Editor PR view shows them.
    pub(crate) fn sync_branch_pull_requests(&self) {
        let shown = self.shows_branch_pull_requests();
        let project = self.active_repo_project().filter(|_| shown);
        self.runtime
            .subscribe_branch_pull_requests(self.active_host_id(), project.as_deref());
    }

    /// Adopts the service's snapshot of `project_id` when it is the active
    /// project and newer than the one held. Returns whether the view changed.
    pub(crate) fn apply_repo_snapshot(&mut self, project_id: &str) -> bool {
        if self.async_refresh.repo_project.as_deref() != Some(project_id) {
            return false;
        }
        let host_id = self.active_host_id();
        let dirty_explorer = host_id.is_local()
            && self
                .runtime
                .repo_state()
                .has_dirty_explorer_dirs(project_id);
        let Some(snapshot) = self.runtime.repo_state_snapshot(host_id, project_id) else {
            self.explorer_revision += u64::from(dirty_explorer);
            return dirty_explorer;
        };
        if snapshot.generation <= self.async_refresh.repo_generation {
            let files_changed = !self.refreshes_git_itself();
            self.git_revision += u64::from(files_changed);
            self.explorer_revision += u64::from(dirty_explorer);
            return files_changed || dirty_explorer;
        }
        let branches_changed = self.repositories.roots.len() != snapshot.status.roots.len()
            || self
                .repositories
                .roots
                .iter()
                .zip(snapshot.status.roots.iter())
                .any(|(old, new)| {
                    old.root_id != new.root_id
                        || old.branch != new.branch
                        || old.upstream != new.upstream
                });
        self.async_refresh.repo_generation = snapshot.generation;
        self.repositories = snapshot.status.clone();
        self.git_revision = self.git_revision.wrapping_add(1);
        self.explorer_revision += u64::from(dirty_explorer);
        let desired_project = self
            .active_repo_project()
            .filter(|_| self.shows_branch_pull_requests());
        let subscription_differs = host_id.is_local()
            && self.runtime.repo_state().subscribed_branch_project() != desired_project;
        if subscription_differs || (branches_changed && desired_project.is_some()) {
            self.sync_branch_pull_requests();
        }
        true
    }

    /// Window focus lets open files of folders without Git follow the disk where the watch
    /// misses a change, revalidates the active project spawn-free and resumes the
    /// pull-request tick; blur pauses the tick.
    pub fn repo_window_focus(&mut self, focused: bool) {
        let host_id = self.active_host_id();
        if focused {
            let project = self
                .active_repo_project()
                .filter(|_| self.refreshes_git_itself());
            self.runtime
                .set_repo_window_focused(host_id, true, project.as_deref());
            let mut roots = self.repositories.roots.iter();
            let has_unwatched_folder = roots.any(|root| root.state != "repository");
            self.git_revision += u64::from(has_unwatched_folder);
        } else {
            self.runtime.set_repo_window_focused(host_id, false, None);
        }
    }

    /// Mirrors the service's linked pull requests (memory only, bounded by its caps).
    pub(crate) fn sync_pull_requests_from_service(&mut self) {
        self.chat_pull_requests = self.runtime.linked_pull_requests(self.active_host_id());
        self.pr_revision = self.pr_revision.wrapping_add(1);
    }

    pub fn thread_pull_requests<'a>(
        &'a self,
        chat_ids: &'a [String],
    ) -> impl Iterator<Item = &'a PullRequestRecord> {
        let linked = &self.chat_pull_requests;
        chat_ids.iter().filter_map(|id| linked.get(id)).flatten()
    }

    /// Links the GitHub pull requests a loaded chat page mentions; the service
    /// fetches new ones at once and reports through `RepoStateChanged`.
    pub(super) fn link_chat_pull_requests(
        &self,
        chat_id: &str,
        page: &sage_acp_store::AcpChatPage,
    ) {
        let urls = extract_github_pr_urls(page);
        if !urls.is_empty() {
            self.runtime
                .link_chat_pull_requests(self.active_host_id(), chat_id, &urls);
        }
    }
    pub(super) fn clear_remote_repos(&mut self, project_id: &str) {
        self.async_refresh.repo_project = Some(project_id.to_owned());
        self.async_refresh.repo_generation = 0;
        self.repositories = empty_repo_status();
        self.editor_folders.selected_pr_url = None;
        self.git_revision = self.git_revision.wrapping_add(1);
        self.sync_branch_pull_requests();
    }
}

pub(super) fn empty_repo_status() -> ProjectRepositoryStatus {
    ProjectRepositoryStatus {
        roots: Vec::new(),
        child_repos: Vec::new(),
        truncated: false,
        elapsed_ms: 0,
    }
}
