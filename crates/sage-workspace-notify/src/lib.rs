//! The Project file watcher behind `workspace-notify-v2`: bound watches,
//! the native watchers of each root, notice relevance and Git relevance, and
//! the batching of notices into events. It knows nothing of Tauri: the app's
//! `workspace_commands::notify` resolves the bound roots from its state and
//! passes the callback that emits each batch.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool},
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;

mod batch;
mod cancel;
mod git_relevance;
#[cfg(windows)]
pub mod overlapped;
mod relevance;
mod tracked;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod unix;
#[cfg(any(not(windows), test, feature = "test-support"))]
pub mod unix_events;
pub mod watch;
#[cfg(windows)]
mod windows;

pub use batch::WorkspaceNotifyBatch;
use cancel::ThreadCounter;
pub use cancel::WatchCancel;
pub use watch::{is_watch_active, is_watch_complete, relative_from_notify_name};

const MAX_IDENTIFIER_BYTES: usize = 512;
const MAX_RESOURCE_PATH_BYTES: usize = 16 * 1024;
const MAX_ROOTS: usize = 8;
const MAX_WATCHES: usize = 8;
pub const OVERFLOW_NOTIFY_ACTION: u32 = 8;
pub const OVERFLOW_RELATIVE_PATH: &str = "lost-notices";
/// Something changed inside the ignored folder the record names.
pub(crate) const IGNORED_BELOW_NOTIFY_ACTION: u32 = 9;

#[derive(Debug)]
pub struct WorkspaceNotifyError {
    code: &'static str,
}

impl WorkspaceNotifyError {
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for WorkspaceNotifyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code)
    }
}

impl std::error::Error for WorkspaceNotifyError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceNotifyNotice {
    pub project_id: String,
    pub project_generation: u64,
    pub transition_epoch: u64,
    pub root_id: String,
    pub relative_path: String,
    pub kind: String,
    /// False for listing/search delivery while Git is decided separately.
    /// Repository decisions and conservative fallbacks omit this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_relevant: Option<bool>,
}

#[derive(Debug)]
pub struct WorkspaceNotifySession {
    project_id: String,
    project_generation: u64,
    transition_epoch: u64,
    roots: BTreeSet<String>,
    queue: Vec<WorkspaceNotifyNotice>,
}

pub fn reject(code: &'static str) -> WorkspaceNotifyError {
    WorkspaceNotifyError { code }
}

fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key))
}

fn bounded_identifier(value: &str) -> bool {
    !value.is_empty() && !value.contains('\0') && value.len() <= MAX_IDENTIFIER_BYTES
}

fn relative_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_RESOURCE_PATH_BYTES
        && !value.contains('\0')
        && !value.contains('\\')
        && !value.starts_with('/')
        && !value.ends_with('/')
        && value
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn safe_counter(value: &Value) -> Option<u64> {
    let number = value.as_i64()?;
    if (0..=9_007_199_254_740_991).contains(&number) {
        Some(number as u64)
    } else {
        None
    }
}

fn stamp(value: &Value) -> Result<(String, u64, u64), WorkspaceNotifyError> {
    if !exact_keys(
        value,
        &["projectId", "projectGeneration", "transitionEpoch"],
    ) {
        return Err(reject("schema-invalid"));
    }
    let project_id = value["projectId"]
        .as_str()
        .filter(|item| bounded_identifier(item))
        .ok_or_else(|| reject("schema-invalid"))?;
    let project_generation =
        safe_counter(&value["projectGeneration"]).ok_or_else(|| reject("schema-invalid"))?;
    let transition_epoch =
        safe_counter(&value["transitionEpoch"]).ok_or_else(|| reject("schema-invalid"))?;
    Ok((project_id.to_string(), project_generation, transition_epoch))
}

fn root_id_value(value: &Value) -> Result<String, WorkspaceNotifyError> {
    if !exact_keys(value, &["rootId"]) {
        return Err(reject("schema-invalid"));
    }
    value["rootId"]
        .as_str()
        .filter(|item| bounded_identifier(item))
        .map(ToOwned::to_owned)
        .ok_or_else(|| reject("schema-invalid"))
}

fn kind_for_action(action: u32) -> Option<&'static str> {
    match action {
        1 | 5 => Some("created"),
        2 | 4 => Some("deleted"),
        3 => Some("changed"),
        OVERFLOW_NOTIFY_ACTION => Some("resync"),
        IGNORED_BELOW_NOTIFY_ACTION => Some("ignored"),
        _ => None,
    }
}

pub fn bind_workspace_notify(
    value: &Value,
) -> Result<WorkspaceNotifySession, WorkspaceNotifyError> {
    if !exact_keys(value, &["stamp", "roots"]) {
        return Err(reject("schema-invalid"));
    }
    let (project_id, project_generation, transition_epoch) = stamp(&value["stamp"])?;
    let Some(roots) = value["roots"].as_array() else {
        return Err(reject("schema-invalid"));
    };
    if roots.is_empty() || roots.len() > MAX_ROOTS {
        return Err(reject("schema-invalid"));
    }
    let mut bound = BTreeSet::new();
    for root in roots {
        let root_id = root_id_value(root)?;
        if !bound.insert(root_id) {
            return Err(reject("schema-invalid"));
        }
    }
    Ok(WorkspaceNotifySession {
        project_id,
        project_generation,
        transition_epoch,
        roots: bound,
        queue: Vec::new(),
    })
}

struct BoundWatch {
    generation: u32,
    session: WorkspaceNotifySession,
    root_paths: Vec<PathBuf>,
    cancel: Arc<WatchCancel>,
    threads: Arc<ThreadCounter>,
    incomplete: Arc<AtomicBool>,
}

struct NotifyRegistry {
    watches: BTreeMap<String, BoundWatch>,
    generations: BTreeMap<String, u32>,
}

fn evict_unused_roots(registry: &NotifyRegistry, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    candidates
        .into_iter()
        .filter(|path| {
            !registry
                .watches
                .values()
                .any(|watch| watch.root_paths.iter().any(|active| active == path))
        })
        .collect()
}

fn registry() -> std::sync::MutexGuard<'static, NotifyRegistry> {
    static REGISTRY: OnceLock<Mutex<NotifyRegistry>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            Mutex::new(NotifyRegistry {
                watches: BTreeMap::new(),
                generations: BTreeMap::new(),
            })
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn apply_watch_workspace_notify(value: &Value) -> Result<u32, WorkspaceNotifyError> {
    let session = bind_workspace_notify(value)?;
    let project_id = session.project_id.clone();
    let cancel = Arc::new(WatchCancel::try_new().map_err(|_| reject("notify-unavailable"))?);
    let (generation, stale_roots) = {
        let mut registry = registry();
        if registry.watches.len() >= MAX_WATCHES && !registry.watches.contains_key(&project_id) {
            return Err(reject("notify-overflow"));
        }
        let generation = registry
            .generations
            .get(&project_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        registry.generations.insert(project_id.clone(), generation);
        let stale_roots = registry
            .watches
            .remove(&project_id)
            .map(|prev| {
                prev.cancel.cancel();
                evict_unused_roots(&registry, prev.root_paths)
            })
            .unwrap_or_default();
        registry.watches.insert(
            project_id,
            BoundWatch {
                generation,
                session,
                root_paths: Vec::new(),
                cancel,
                threads: Arc::new(ThreadCounter::default()),
                incomplete: Arc::new(AtomicBool::new(false)),
            },
        );
        (generation, stale_roots)
    };
    tracked::evict_roots(&stale_roots);
    Ok(generation)
}

pub fn apply_unwatch_workspace_notify(value: &Value) -> Result<(), WorkspaceNotifyError> {
    if !exact_keys(value, &["projectId"]) {
        return Err(reject("schema-invalid"));
    }
    let project_id = value["projectId"]
        .as_str()
        .filter(|item| bounded_identifier(item))
        .ok_or_else(|| reject("schema-invalid"))?;
    // Free Quick Open's index for the closing Project, even if it was never watched.
    sage_workspace::path_index::set_watched(project_id, false);
    sage_workspace::path_index::forget_project(project_id);
    let stale_roots = {
        let mut registry = registry();
        let Some(watch) = registry.watches.remove(project_id) else {
            return Err(reject("notify-substituted"));
        };
        watch.cancel.cancel();
        evict_unused_roots(&registry, watch.root_paths)
    };
    tracked::evict_roots(&stale_roots);
    Ok(())
}

pub fn apply_unwatch_if_generation(
    project_id: &str,
    generation: u32,
) -> Result<(), WorkspaceNotifyError> {
    let stale_roots = {
        let mut registry = registry();
        let Some(watch) = registry.watches.get(project_id) else {
            return Err(reject("notify-substituted"));
        };
        if watch.generation != generation {
            return Ok(());
        }
        let watch = registry
            .watches
            .remove(project_id)
            .expect("generation held");
        watch.cancel.cancel();
        evict_unused_roots(&registry, watch.root_paths)
    };
    sage_workspace::path_index::set_watched(project_id, false);
    sage_workspace::path_index::invalidate_project(project_id);
    tracked::evict_roots(&stale_roots);
    Ok(())
}

/// Cancels every active workspace watch and drains watcher/emitter threads cleanly on shutdown.
pub fn cancel_all_workspace_watches() {
    let watches: Vec<BoundWatch> = {
        let mut reg = registry();
        std::mem::take(&mut reg.watches).into_values().collect()
    };
    sage_workspace::path_index::clear_watched();
    for watch in &watches {
        watch.cancel.cancel();
    }
    tracked::clear_cache();
    for watch in &watches {
        watch.threads.wait_zero(Duration::from_millis(500));
    }
}

pub fn drain_queued_workspace_notices(project_id: &str) -> Vec<WorkspaceNotifyNotice> {
    registry()
        .watches
        .get_mut(project_id)
        .map(|watch| std::mem::take(&mut watch.session.queue))
        .unwrap_or_default()
}

fn emit_queued_workspace_notices(
    emit: &(dyn Fn(batch::WorkspaceNotifyBatch) + Send + Sync),
    bind: &Value,
) {
    let Some(project_id) = bind
        .get("stamp")
        .and_then(|stamp| stamp.get("projectId"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let notices = drain_queued_workspace_notices(project_id);
    if !notices.is_empty() {
        emit(batch::WorkspaceNotifyBatch { notices });
    }
}

/// Binds the watch `value` asks for and starts its root watchers, returning
/// the watch's generation. `resolve_roots` turns the bound root IDs into
/// their authenticated paths, and `emit` sends each batch of notices.
pub fn watch_workspace_notify(
    value: &Value,
    resolve_roots: impl FnOnce(
        &str,
        &BTreeSet<String>,
    ) -> Result<Vec<(String, PathBuf)>, WorkspaceNotifyError>,
    emit: Arc<dyn Fn(batch::WorkspaceNotifyBatch) + Send + Sync>,
) -> Result<u32, WorkspaceNotifyError> {
    let project_id = value
        .pointer("/stamp/projectId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let generation = apply_watch_workspace_notify(value).inspect_err(|_| {
        if !project_id.is_empty() {
            sage_workspace::path_index::set_watched(&project_id, false);
            sage_workspace::path_index::invalidate_project(&project_id);
        }
    })?;
    let roots = watch::workspace_notify_bound_roots(&project_id);
    // Drop any cached Quick Open index built before this watch started (or during an unwatched gap).
    sage_workspace::path_index::invalidate_project(&project_id);
    if let Err(error) = roots.as_ref().map_or_else(
        || Err(reject("notify-substituted")),
        |root_ids| {
            let paths = resolve_roots(&project_id, root_ids)?;
            watch::record_watch_roots(&project_id, generation, &paths);
            // Mark watched and focused before spawning watcher threads so an immediate
            // startup failure calling `apply_unwatch_if_generation` cannot be overwritten.
            sage_workspace::path_index::set_watched(&project_id, true);
            sage_workspace::path_index::focus_project(&project_id);
            let emit = Arc::clone(&emit);
            watch::start_workspace_notify_watchers(&project_id, generation, paths, move |batch| {
                emit(batch)
            })
        },
    ) {
        let _ = apply_unwatch_if_generation(&project_id, generation);
        return Err(error);
    }
    emit_queued_workspace_notices(emit.as_ref(), value);
    Ok(generation)
}

impl WorkspaceNotifySession {
    pub fn classify(
        &self,
        root_id: &str,
        relative: &str,
        action: u32,
    ) -> Result<Option<WorkspaceNotifyNotice>, WorkspaceNotifyError> {
        if !bounded_identifier(root_id) || !relative_path(relative) {
            return Err(reject("schema-invalid"));
        }
        let Some(kind) = kind_for_action(action) else {
            return Ok(None);
        };
        if !self.roots.contains(root_id) {
            return Ok(None);
        }
        Ok(Some(WorkspaceNotifyNotice {
            project_id: self.project_id.clone(),
            project_generation: self.project_generation,
            transition_epoch: self.transition_epoch,
            root_id: root_id.to_string(),
            relative_path: relative.to_string(),
            kind: kind.to_string(),
            git_relevant: None,
        }))
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
