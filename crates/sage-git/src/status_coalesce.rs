use std::{
    collections::HashMap,
    future::Future,
    hash::Hash,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use sage_core::{
    error::{AppError, AppResult},
    sync::lock,
};
use sage_domain::repository::{FileChange, ProjectRepositoryStatus, RootRepositoryStatus};
use sage_workspace::Workspace;
use tokio::sync::watch;

use crate::{
    branches::{LocalBranchList, compose_current_named_branch},
    history::RecentCommitList,
    in_progress::InProgress,
    parse::NumstatByPath,
    remotes::RemoteList,
};

#[derive(Clone, Debug)]
pub struct DeferredStatusWork {
    pub(crate) root_id: String,
    pub(crate) ref_stamp: u64,
    pub(crate) status_hash: u64,
    pub(crate) worktree_stat_hash: u64,
    pub(crate) branch: Option<String>,
    pub(crate) branch_oid: Option<String>,
    pub(crate) needs_ref_metadata: bool,
    pub(crate) cached_diff_base: Option<String>,
    pub(crate) needs_numstat: bool,
    pub(crate) changes: Vec<FileChange>,
}

impl DeferredStatusWork {
    pub fn root_id(&self) -> &str {
        &self.root_id
    }

    pub fn needs_ref_metadata(&self) -> bool {
        self.needs_ref_metadata
    }

    pub fn needs_numstat(&self) -> bool {
        self.needs_numstat
    }

    pub(crate) fn rebind_root_id(&mut self, root_id: &str) {
        if self.root_id == root_id {
            return;
        }
        self.root_id = root_id.to_owned();
        for change in &mut self.changes {
            change.resource.root_id = root_id.to_owned();
            if let Some(original) = &mut change.original_resource {
                original.root_id = root_id.to_owned();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RefMetadataEnrichment {
    pub(crate) branches: LocalBranchList,
    pub(crate) history: RecentCommitList,
    pub(crate) remotes: RemoteList,
    pub(crate) in_progress: InProgress,
}

#[derive(Clone, Debug)]
pub(crate) struct NumstatEnrichment {
    pub(crate) tracked: NumstatByPath,
    pub(crate) untracked: NumstatByPath,
    pub(crate) truncated: bool,
}

#[derive(Clone, Debug)]
pub struct StatusEnrichment {
    pub(crate) ref_metadata: Option<RefMetadataEnrichment>,
    pub(crate) numstat: Option<NumstatEnrichment>,
}

#[derive(Clone, Debug)]
pub(crate) struct FastStatusResult {
    pub(crate) status: RootRepositoryStatus,
    pub(crate) deferred: Option<DeferredStatusWork>,
}

#[derive(Clone, Debug)]
pub struct DeferredRootWork {
    pub(crate) is_child: bool,
    pub(crate) index: usize,
    pub(crate) child_prefix: Option<String>,
    pub(crate) workspace: Workspace,
    pub(crate) work: DeferredStatusWork,
}

#[derive(Clone, Debug)]
pub struct StagedProjectStatus {
    pub status: ProjectRepositoryStatus,
    pub deferred: Vec<DeferredRootWork>,
}

impl StagedProjectStatus {
    pub fn has_deferred(&self) -> bool {
        !self.deferred.is_empty()
    }
}

pub fn apply_status_enrichment(status: &mut RootRepositoryStatus, enrichment: StatusEnrichment) {
    if let Some(meta) = enrichment.ref_metadata {
        let listed = compose_current_named_branch(meta.branches, status.branch.as_deref());
        status.branches = listed.names;
        status.branches_truncated = listed.truncated;
        status.recent_commits = meta.history.commits;
        status.recent_commits_truncated = meta.history.truncated;
        status.remotes = meta.remotes.names;
        status.remotes_truncated = meta.remotes.truncated;
        status.merge_in_progress = meta.in_progress.merge;
        status.rebase_in_progress = meta.in_progress.rebase;
        status.cherry_pick_in_progress = meta.in_progress.cherry_pick;
        status.revert_in_progress = meta.in_progress.revert;
    }
    if let Some(numstat) = enrichment.numstat {
        for change in &mut status.changes {
            let stats = if change.worktree_status == "untracked" {
                &numstat.untracked
            } else {
                &numstat.tracked
            };
            if let Some((additions, deletions)) = stats.get(&change.resource.relative_path) {
                change.additions = *additions;
                change.deletions = *deletions;
            }
        }
        status.truncated |= numstat.truncated;
    }
}

pub(crate) fn apply_child_status_enrichment(
    status: &mut RootRepositoryStatus,
    child_name: &str,
    enrichment: StatusEnrichment,
) {
    if let Some(meta) = enrichment.ref_metadata {
        status.remotes = meta.remotes.names;
        status.remotes_truncated = meta.remotes.truncated;
        status.merge_in_progress = meta.in_progress.merge;
        status.rebase_in_progress = meta.in_progress.rebase;
        status.cherry_pick_in_progress = meta.in_progress.cherry_pick;
        status.revert_in_progress = meta.in_progress.revert;
    }
    if let Some(numstat) = enrichment.numstat {
        let prefix = format!("{child_name}/");
        for change in &mut status.changes {
            let rel = change
                .resource
                .relative_path
                .strip_prefix(&prefix)
                .unwrap_or(change.resource.relative_path.as_str());
            let stats = if change.worktree_status == "untracked" {
                &numstat.untracked
            } else {
                &numstat.tracked
            };
            if let Some((additions, deletions)) = stats.get(rel) {
                change.additions = *additions;
                change.deletions = *deletions;
            }
        }
        status.truncated |= numstat.truncated;
    }
}

pub(crate) fn rebind_root_id(status: &mut RootRepositoryStatus, root_id: &str) {
    if status.root_id == root_id {
        return;
    }
    status.root_id = root_id.to_owned();
    for change in &mut status.changes {
        change.resource.root_id = root_id.to_owned();
        if let Some(original) = &mut change.original_resource {
            original.root_id = root_id.to_owned();
        }
    }
}

type FlightOutcome<V> = Arc<AppResult<V>>;
type FlightRx<V> = watch::Receiver<Option<FlightOutcome<V>>>;
type DeferredFlightKey = (PathBuf, u64, u64, u64, bool, bool);

struct FlightTable<K, V> {
    next_id: u64,
    entries: HashMap<K, (u64, FlightRx<V>)>,
}

impl<K, V> Default for FlightTable<K, V> {
    fn default() -> Self {
        Self {
            next_id: 0,
            entries: HashMap::new(),
        }
    }
}

fn fast_flights() -> &'static Mutex<FlightTable<PathBuf, FastStatusResult>> {
    static TABLE: OnceLock<Mutex<FlightTable<PathBuf, FastStatusResult>>> = OnceLock::new();
    TABLE.get_or_init(Mutex::default)
}

fn deferred_flights() -> &'static Mutex<FlightTable<DeferredFlightKey, StatusEnrichment>> {
    static TABLE: OnceLock<Mutex<FlightTable<DeferredFlightKey, StatusEnrichment>>> =
        OnceLock::new();
    TABLE.get_or_init(Mutex::default)
}

pub(crate) async fn coalesce_fast<F, Fut>(
    root: &Path,
    root_id: &str,
    run: F,
) -> AppResult<FastStatusResult>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = AppResult<FastStatusResult>> + Send + 'static,
{
    let mut result = coalesce_flight(fast_flights(), root.to_path_buf(), run).await?;
    rebind_root_id(&mut result.status, root_id);
    if let Some(deferred) = &mut result.deferred {
        deferred.rebind_root_id(root_id);
    }
    Ok(result)
}

pub(crate) async fn coalesce_deferred<F, Fut>(
    root: &Path,
    work: &DeferredStatusWork,
    run: F,
) -> AppResult<StatusEnrichment>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = AppResult<StatusEnrichment>> + Send + 'static,
{
    let key = (
        root.to_path_buf(),
        work.ref_stamp,
        work.status_hash,
        work.worktree_stat_hash,
        work.needs_ref_metadata,
        work.needs_numstat,
    );
    coalesce_flight(deferred_flights(), key, run).await
}

struct FlightGuard<K: Eq + Hash + Clone + Send + 'static, V: Send + Sync + 'static> {
    table: &'static Mutex<FlightTable<K, V>>,
    key: Option<K>,
    id: u64,
    tx: Option<watch::Sender<Option<FlightOutcome<V>>>>,
}

impl<K: Eq + Hash + Clone + Send + 'static, V: Send + Sync + 'static> FlightGuard<K, V> {
    fn remove_entry(&mut self) {
        let Some(key) = self.key.take() else {
            return;
        };
        let mut guard = lock(self.table);
        if guard
            .entries
            .get(&key)
            .is_some_and(|(active_id, _)| *active_id == self.id)
        {
            guard.entries.remove(&key);
        }
    }

    fn finish(mut self, outcome: AppResult<V>) {
        // Remove before waking waiters so a follow-up call immediately after wakeup starts fresh.
        self.remove_entry();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(Arc::new(outcome)));
        }
    }
}

impl<K: Eq + Hash + Clone + Send + 'static, V: Send + Sync + 'static> Drop for FlightGuard<K, V> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            self.remove_entry();
            let _ = tx.send(Some(Arc::new(Err(AppError::TaskInterrupted(
                "Git status flight interrupted".into(),
            )))));
        }
    }
}

async fn coalesce_flight<K, V, F, Fut>(
    table: &'static Mutex<FlightTable<K, V>>,
    key: K,
    run: F,
) -> AppResult<V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + Sync + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = AppResult<V>> + Send + 'static,
{
    let mut rx = {
        let mut guard = lock(table);
        if let Some((_, existing)) = guard.entries.get(&key) {
            existing.clone()
        } else {
            guard.next_id = guard.next_id.wrapping_add(1);
            let id = guard.next_id;
            let (tx, rx) = watch::channel(None);
            guard.entries.insert(key.clone(), (id, rx.clone()));
            drop(guard);
            let guard = FlightGuard {
                table,
                key: Some(key),
                id,
                tx: Some(tx),
            };
            tokio::spawn(async move {
                let outcome = run().await;
                guard.finish(outcome);
            });
            rx
        }
    };
    let _ = rx.wait_for(Option::is_some).await;
    let borrowed = rx.borrow();
    match borrowed.as_deref() {
        Some(Ok(value)) => Ok(value.clone()),
        Some(Err(error)) => Err(clone_app_error(error)),
        None => Err(AppError::TaskInterrupted(
            "Git status flight ended without a result".into(),
        )),
    }
}

fn clone_app_error(error: &AppError) -> AppError {
    match error {
        AppError::InvalidRequest(msg) => AppError::InvalidRequest(msg.clone()),
        AppError::ComputerDidNotAnswer(msg) => AppError::ComputerDidNotAnswer(msg.clone()),
        AppError::Unsupported(msg) => AppError::Unsupported(msg.clone()),
        AppError::Io(io_err) => {
            AppError::Io(std::io::Error::new(io_err.kind(), io_err.to_string()))
        }
        AppError::ResourceLimit(msg) => AppError::ResourceLimit(msg.clone()),
        AppError::Git(msg) => AppError::Git(msg.clone()),
        AppError::UnsafeRepositoryConfig(msg) => AppError::UnsafeRepositoryConfig(msg.clone()),
        AppError::RepositoryOutsideRoot(layout) => AppError::RepositoryOutsideRoot(*layout),
        AppError::GitCredentialHelper(failure) => AppError::GitCredentialHelper(*failure),
        AppError::GitEffectUnknown(msg) => AppError::GitEffectUnknown(msg.clone()),
        AppError::GitTimedOut {
            seconds,
            may_be_done,
            detail,
        } => AppError::GitTimedOut {
            seconds: *seconds,
            may_be_done: *may_be_done,
            detail: detail.clone(),
        },
        AppError::GitContainment { state, message } => AppError::GitContainment {
            state: *state,
            message: message.clone(),
        },
        AppError::TaskInterrupted(msg) => AppError::TaskInterrupted(msg.clone()),
        other => AppError::Git(other.to_string()),
    }
}
