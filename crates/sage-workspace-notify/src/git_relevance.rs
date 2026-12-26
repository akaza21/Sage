use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_core::error::AppError;
use sage_workspace::ignore_rules::{FolderChain, IgnoreRules, RuleFiles};

use super::{MAX_ROOTS, MAX_WATCHES, batch::WorkspaceNotifyBatch, cancel::WatchCancel, tracked};

pub(super) const MAX_GIT_PATHS: usize = super::batch::MAX_BATCH_NOTICES;
const MAX_GIT_PATH_BYTES: usize = 1024 * 1024;

#[derive(Debug, Default)]
struct GitGroup {
    paths: BTreeMap<String, bool>,
    collapsed: bool,
}

#[derive(Debug, Default)]
pub(super) struct GitWindow {
    // Empty key: ordinary paths. Other keys: ignored ancestor operands with
    // trailing slashes.
    groups: BTreeMap<String, GitGroup>,
    paths: usize,
    bytes: usize,
    overflow: bool,
}

impl GitWindow {
    pub(super) fn push(
        &mut self,
        path: &str,
        directory: bool,
        moved: bool,
        ignored_folder: Option<&str>,
    ) {
        if self.overflow {
            return;
        }
        let folder = ignored_folder.map_or_else(String::new, |folder| format!("{folder}/"));
        if self
            .groups
            .get(&folder)
            .is_some_and(|group| group.collapsed)
        {
            return;
        }
        // The trailing `/` keeps directory-only ignore rules working.
        let operand = if directory {
            format!("{path}/")
        } else {
            path.to_owned()
        };
        let group = self.groups.entry(folder.clone()).or_insert_with(|| {
            self.bytes += folder.len();
            GitGroup::default()
        });
        if let Some(previous) = group.paths.get_mut(&operand) {
            *previous |= moved;
            return;
        }
        self.paths += 1;
        self.bytes += operand.len() + 1;
        group.paths.insert(operand, moved);
        if self.over_budget() {
            self.compact();
            if self.over_budget() {
                self.overflow = true;
                self.groups.clear();
            }
        }
    }

    fn over_budget(&self) -> bool {
        self.paths > MAX_GIT_PATHS || self.bytes > MAX_GIT_PATH_BYTES
    }

    fn compact(&mut self) {
        self.paths = 0;
        self.bytes = 0;
        for (folder, group) in &mut self.groups {
            if !folder.is_empty() {
                group.paths.clear();
                group.collapsed = true;
                self.paths += 1;
                self.bytes += folder.len() + 1;
            } else {
                self.paths += group.paths.len();
                self.bytes += group.paths.keys().map(|path| path.len() + 1).sum::<usize>();
            }
        }
    }

    async fn irrelevant(&self, root: &Path, cancelled: Arc<AtomicBool>) -> Result<bool, AppError> {
        if self.overflow
            || self.paths == 0
            || !root.join(".git").exists()
            || self.groups.get("").is_some_and(|group| {
                group.paths.contains_key(".git") || group.paths.contains_key(".git/")
            })
        {
            return Ok(false);
        }
        let mut paths = BTreeMap::new();
        for (folder, group) in &self.groups {
            if group.collapsed {
                // `moved` asks the tracked lookup about all descendants, even
                // when this window contains only file edits inside the folder.
                paths.insert(folder.clone(), true);
            } else {
                for (path, moved) in &group.paths {
                    paths
                        .entry(path.clone())
                        .and_modify(|previous| *previous |= *moved)
                        .or_insert(*moved);
                }
            }
        }
        let rules = IgnoreRules::load(root, true, None);
        let root_chain = rules.enter(
            &FolderChain::default(),
            "",
            RuleFiles::probe(root).git_only(),
        );
        let mut cache: HashMap<String, (FolderChain, bool)> = HashMap::new();
        for operand in paths.keys() {
            let explicit_dir = operand.ends_with('/');
            let rel = operand.trim_end_matches('/');
            if !is_git_ignored(root, &rules, &root_chain, &mut cache, rel, explicit_dir) {
                return Ok(false);
            }
        }
        if !rules.every_source_honoured() {
            return Ok(false);
        }
        tracked::all_untracked(root, &paths, cancelled).await
    }
}

fn is_git_ignored(
    root: &Path,
    rules: &IgnoreRules,
    root_chain: &FolderChain,
    cache: &mut HashMap<String, (FolderChain, bool)>,
    relative: &str,
    explicit_dir: bool,
) -> bool {
    if relative.is_empty() {
        return false;
    }
    let mut chain = root_chain.clone();
    for (slash, _) in relative.match_indices('/') {
        let prefix = &relative[..slash];
        if let Some((cached_chain, ignored)) = cache.get(prefix) {
            if *ignored {
                return true;
            }
            chain = cached_chain.clone();
            continue;
        }
        let ignored = rules.is_ignored(&chain, prefix, true);
        if ignored {
            cache.insert(prefix.to_owned(), (chain, true));
            return true;
        }
        chain = rules.enter(
            &chain,
            prefix,
            RuleFiles::probe(&root.join(prefix)).git_only(),
        );
        cache.insert(prefix.to_owned(), (chain.clone(), false));
    }
    let is_dir = explicit_dir || root.join(relative).is_dir();
    rules.is_ignored(&chain, relative, is_dir)
}

// Shared across watch generations: rebinding cannot overlap the old window's
// cleanup. An unconfirmed process exit blocks future queries for that root.
type RootGate = Arc<tokio::sync::Mutex<bool>>;
static ROOT_GATES: LazyLock<Mutex<HashMap<PathBuf, RootGate>>> = LazyLock::new(Mutex::default);

fn root_gate(root: &Path) -> Option<RootGate> {
    let mut gates = sage_core::sync::lock(&ROOT_GATES);
    #[cfg(windows)]
    let key = PathBuf::from(root.to_string_lossy().to_lowercase());
    #[cfg(not(windows))]
    let key = root.to_path_buf();
    if !gates.contains_key(&key) && gates.len() >= MAX_ROOTS * MAX_WATCHES {
        gates.retain(|_, gate| {
            Arc::strong_count(gate) > 1 || gate.try_lock().map_or(true, |safe| !*safe)
        });
    }
    if !gates.contains_key(&key) && gates.len() >= MAX_ROOTS * MAX_WATCHES {
        return None;
    }
    Some(Arc::clone(
        gates
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(true))),
    ))
}

struct Root {
    path: PathBuf,
    gate: Option<RootGate>,
}

pub(super) struct GitRefresh {
    roots: HashMap<String, Root>,
}

impl GitRefresh {
    pub(super) fn new(roots: Vec<(String, PathBuf)>) -> Self {
        Self {
            roots: roots
                .into_iter()
                .map(|(id, path)| {
                    let gate = root_gate(&path);
                    (id, Root { path, gate })
                })
                .collect(),
        }
    }

    /// Listing/search notices never await Git. Each admitted root owns one
    /// asynchronous decision, with no queue behind a running/unsafe root.
    pub(super) fn emit(
        &self,
        batch: WorkspaceNotifyBatch,
        windows: HashMap<String, GitWindow>,
        cancel: &Arc<WatchCancel>,
        emit: Arc<dyn Fn(WorkspaceNotifyBatch) + Send + Sync>,
    ) {
        self.emit_with(
            batch,
            windows,
            cancel,
            emit,
            sage_git::budget::READ,
            |window, path, stop| async move { window.irrelevant(&path, stop).await },
        );
    }

    pub(super) fn emit_with<F, Fut>(
        &self,
        mut batch: WorkspaceNotifyBatch,
        mut windows: HashMap<String, GitWindow>,
        cancel: &Arc<WatchCancel>,
        emit: Arc<dyn Fn(WorkspaceNotifyBatch) + Send + Sync>,
        budget: std::time::Duration,
        runner: F,
    ) where
        F: Fn(GitWindow, PathBuf, Arc<AtomicBool>) -> Fut + Clone + Send + 'static,
        Fut: std::future::Future<Output = Result<bool, AppError>> + Send + 'static,
    {
        let deadline = tokio::time::Instant::now() + budget;
        let mut pending = Vec::new();
        for (id, root) in &self.roots {
            if batch
                .notices
                .iter()
                .any(|n| &n.root_id == id && n.kind == "resync")
            {
                continue;
            }
            let Some(window) = windows.remove(id) else {
                continue;
            };
            let notices: Vec<_> = batch
                .notices
                .iter()
                .filter(|notice| &notice.root_id == id)
                .cloned()
                .map(|mut notice| {
                    notice.kind = "repository".into();
                    notice.git_relevant = None;
                    notice
                })
                .collect();
            if notices.is_empty() {
                continue;
            }
            let Some(guard) = root
                .gate
                .as_ref()
                .and_then(|gate| Arc::clone(gate).try_lock_owned().ok())
                .filter(|safe| **safe)
            else {
                continue;
            };
            for notice in &mut batch.notices {
                if &notice.root_id == id {
                    notice.git_relevant = Some(false);
                }
            }
            pending.push((
                guard,
                window,
                root.path.clone(),
                WorkspaceNotifyBatch { notices },
            ));
        }
        if cancel.is_cancelled() {
            return;
        }
        emit(batch);
        for (mut safe, window, path, decision) in pending {
            let cancel = Arc::clone(cancel);
            let emit = Arc::clone(&emit);
            let runner = runner.clone();
            sage_core::rt::spawn(async move {
                let stop = Arc::new(AtomicBool::new(false));
                let query = runner(window, path, Arc::clone(&stop));
                tokio::pin!(query);
                let result = tokio::select! {
                    result = &mut query => result,
                    () = tokio::time::sleep_until(deadline) => {
                        if !cancel.is_cancelled() {
                            emit(decision.clone());
                        }
                        stop.store(true, Ordering::Release);
                        let result = query.await;
                        if matches!(result, Err(AppError::GitContainment { .. })) { *safe = false; }
                        return;
                    }
                    () = wait_cancelled(&cancel) => {
                        stop.store(true, Ordering::Release);
                        let result = query.await;
                        if matches!(result, Err(AppError::GitContainment { .. })) { *safe = false; }
                        return;
                    }
                };
                let irrelevant = match result {
                    Ok(irrelevant) => irrelevant,
                    Err(AppError::GitContainment { .. }) => {
                        *safe = false;
                        false
                    }
                    Err(_) => false,
                };
                if !irrelevant && !cancel.is_cancelled() {
                    emit(decision);
                }
            });
        }
    }
}

async fn wait_cancelled(cancel: &WatchCancel) {
    while !cancel.is_cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[cfg(test)]
mod delivery_tests;
