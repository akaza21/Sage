//! Sage's shared repository state. One [`RepoStateService`] per backend owns:
//!
//! - Git status snapshots per project with single-flight coalescing and a
//!   monotone `generation`, so a late result never overwrites a newer one;
//! - spawn-free branch hints read from `HEAD` for projects that are not active;
//! - invalidation from Sage's own mutations, turn ends, window focus (gated by
//!   `sage_git::change_stamp`) and the `sage-workspace-notify` watcher;
//! - pull-request state through the contained `gh` GraphQL adapter, persisted
//!   once per `(host, repo, number)` so every linked chat sees one refresh.
//!
//! The UI reads snapshots and never starts `git` or `gh` itself.

mod branch_hint;
mod files_on_disk;
pub mod forge;
mod git_compute;
mod git_state;
mod pr_api;
mod pr_apply;
mod pr_branches;
mod pr_dedup;
mod pr_refresh;
mod pr_snapshot;
mod prs;
mod watch;
mod watch_tracker;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sage_core::error::AppResult;
use sage_workbench_store::{PullRequestRecord, SettingsStore};

pub use branch_hint::{BranchHint, branch_hint, remote_url};
pub use files_on_disk::{FileChange, FilesOnDisk};
pub use forge::{
    ForgeError, ForgeStatus, GhConfig, PrKey, RemoteIdentity, parse_pr_url, parse_remote_url,
};
pub use git_state::{ProjectRepoSnapshot, RefreshHold, RefreshReason};
pub use pr_snapshot::{BranchPullRequestTotal, PullRequestsSnapshot};
pub use watch_tracker::WatchDirtyDirs;

/// One verified project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSpec {
    pub root_id: String,
    pub path: PathBuf,
}

/// Resolves a project's verified roots (the app reads them from its database).
pub type RootsResolver = Arc<dyn Fn(&str) -> AppResult<Vec<RootSpec>> + Send + Sync>;

/// What changed, for the UI to re-read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoStateEvent {
    GitChanged {
        project_id: String,
        generation: u64,
    },
    GitUnavailable {
        project_id: String,
    },
    /// Files changed while the watch leaves Git alone.
    FilesChanged {
        project_id: String,
    },
    PullRequestsChanged,
}

pub type RepoStateSink = Arc<dyn Fn(RepoStateEvent) + Send + Sync>;

pub struct RepoStateConfig {
    pub runtime: tokio::runtime::Handle,
    pub roots: RootsResolver,
    /// Where pull requests persist; `None` keeps them in memory only.
    pub settings: Option<SettingsStore>,
    pub gh: GhConfig,
    pub events: RepoStateSink,
}

/// Cheap to clone; all clones share one state.
#[derive(Clone)]
pub struct RepoStateService {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) roots: RootsResolver,
    pub(crate) settings: Option<SettingsStore>,
    pub(crate) gh: Mutex<GhConfig>,
    pub(crate) events: RepoStateSink,
    pub(crate) git: git_state::GitStates,
    pub(crate) prs: prs::PrRegistry,
    pub(crate) link_writer: Option<tokio::sync::mpsc::Sender<(String, Vec<PullRequestRecord>)>>,
    pub(crate) forge: forge::ForgeHosts,
    pub(crate) watch: watch::WatchState,
}

impl Inner {
    pub(crate) fn gh(&self) -> GhConfig {
        sage_core::sync::lock(&self.gh).clone()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.watch.stop();
    }
}

impl RepoStateService {
    /// Builds the service and loads persisted pull-request links off the caller's thread.
    pub fn new(config: RepoStateConfig) -> Self {
        let link_writer = config.settings.clone().map(|settings| {
            let (tx, rx) = tokio::sync::mpsc::channel(1024);
            pr_api::spawn_link_writer(&config.runtime, settings, rx);
            tx
        });
        let inner = Arc::new(Inner {
            runtime: config.runtime,
            roots: config.roots,
            settings: config.settings,
            gh: Mutex::new(config.gh),
            events: config.events,
            git: git_state::GitStates::default(),
            prs: prs::PrRegistry::default(),
            link_writer,
            forge: forge::ForgeHosts::default(),
            watch: watch::WatchState::default(),
        });
        pr_api::load_persisted(&inner);
        Self { inner }
    }

    /// Window focus: re-checks stamps of the watched project and due pull requests.
    pub fn window_focused(&self, project_id: Option<&str>) {
        self.set_window_focused(true);
        self.inner
            .forge
            .expire_unready_on_focus(sage_core::time::now_millis());
        if let Some(project_id) = project_id {
            self.refresh_if_changed(project_id);
        }
        self.refresh_due_pull_requests();
    }

    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.inner
    }

    /// Replaces the active `gh` configuration and immediately partitions/purges
    /// cached pull-request and forge state for any host whose account identity changed.
    pub fn set_gh_config(&self, gh: GhConfig) {
        *sage_core::sync::lock(&self.inner.gh) = gh;
        pr_refresh::sync_all_identities(&self.inner);
    }
}

impl Inner {
    pub(crate) fn emit(&self, event: RepoStateEvent) {
        (self.events)(event);
    }
}
