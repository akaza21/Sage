//! The Project file watcher behind `workspace-notify-v2`: bound watches,
//! the native watchers of each root, notice relevance and Git relevance, and
//! the batching of notices into events. It knows nothing of Tauri: the app's
//! `workspace_commands::notify` resolves the bound roots from its state and
//! passes the callback that emits each batch.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::Serialize;
use serde_json::Value;

mod batch;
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
pub use watch::relative_from_notify_name;

const MAX_IDENTIFIER_BYTES: usize = 512;
const MAX_RESOURCE_PATH_BYTES: usize = 16 * 1024;
const MAX_ROOTS: usize = 8;
const MAX_WATCHES: usize = 8;
pub const OVERFLOW_NOTIFY_ACTION: u32 = 8;
pub const OVERFLOW_RELATIVE_PATH: &str = "lost-notices";
/// Something changed inside the ignored folder the record names.
pub(crate) const IGNORED_BELOW_NOTIFY_ACTION: u32 = 9;

/// Each event carries a [`batch::WorkspaceNotifyBatch`].
pub const WORKSPACE_NOTIFY_EVENT: &str = "workspace-notify-v2";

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

#[cfg(test)]
pub fn workspace_notify_event_name() -> &'static str {
    WORKSPACE_NOTIFY_EVENT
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
    cancelled: Arc<AtomicBool>,
}

struct NotifyRegistry {
    watches: BTreeMap<String, BoundWatch>,
    generations: BTreeMap<String, u32>,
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

pub fn cancel_all_workspace_watches() -> bool {
    for watch in registry().watches.values() {
        watch.cancelled.store(true, Ordering::Release);
    }
    git_relevance::wait_for_queries()
}

pub fn apply_watch_workspace_notify(value: &Value) -> Result<u32, WorkspaceNotifyError> {
    let session = bind_workspace_notify(value)?;
    let project_id = session.project_id.clone();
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
    if let Some(previous) = registry.watches.remove(&project_id) {
        previous.cancelled.store(true, Ordering::Release);
    }
    registry.watches.insert(
        project_id,
        BoundWatch {
            generation,
            session,
            cancelled: Arc::new(AtomicBool::new(false)),
        },
    );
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
    sage_workspace::path_index::forget_project(project_id);
    let mut registry = registry();
    let Some(watch) = registry.watches.remove(project_id) else {
        return Err(reject("notify-substituted"));
    };
    watch.cancelled.store(true, Ordering::Release);
    Ok(())
}

pub fn apply_unwatch_if_generation(
    project_id: &str,
    generation: u32,
) -> Result<(), WorkspaceNotifyError> {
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
    watch.cancelled.store(true, Ordering::Release);
    Ok(())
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
    let generation = apply_watch_workspace_notify(value)?;
    let project_id = value
        .get("stamp")
        .and_then(|stamp| stamp.get("projectId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let roots = watch::workspace_notify_bound_roots(&project_id);
    if let Err(error) = roots.as_ref().map_or_else(
        || Err(reject("notify-substituted")),
        |root_ids| {
            let paths = resolve_roots(&project_id, root_ids)?;
            let emit = Arc::clone(&emit);
            watch::start_workspace_notify_watchers(&project_id, generation, paths, move |batch| {
                emit(batch)
            })
        },
    ) {
        let _ = apply_unwatch_if_generation(&project_id, generation);
        return Err(error);
    }
    // The newly watched Project is the active one; other Quick Open indexes go.
    sage_workspace::path_index::focus_project(&project_id);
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
mod tests {
    use super::watch::{authenticate_workspace_notify_root, deliver_workspace_notify_action};
    use super::*;
    use serde_json::{Value, json};
    use std::sync::{Mutex, OnceLock};

    fn stamp_json() -> Value {
        json!({ "projectId": "project-a", "projectGeneration": 3, "transitionEpoch": 7 })
    }

    fn bound() -> Value {
        json!({ "stamp": stamp_json(), "roots": [{ "rootId": "root-a" }] })
    }

    fn with_isolated_watches<T>(body: impl FnOnce() -> T) -> T {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        {
            let mut r = registry();
            r.watches.clear();
            r.generations.clear();
        }
        let result = body();
        {
            let mut r = registry();
            r.watches.clear();
            r.generations.clear();
        }
        result
    }

    #[test]
    fn bind_and_classify_validate_schema_bounds_and_actions() {
        let roots: Vec<Value> = (0..8)
            .map(|i| json!({ "rootId": format!("root-{i}") }))
            .collect();
        assert!(bind_workspace_notify(&json!({ "stamp": stamp_json(), "roots": roots })).is_ok());

        for bad in [
            json!({}),
            json!({ "stamp": stamp_json(), "roots": [] }),
            json!({ "stamp": stamp_json(), "roots": [{ "rootId": "a" }, { "rootId": "a" }] }),
            json!({ "stamp": stamp_json(), "roots": [{ "rootId": "a\0b" }] }),
            json!({ "stamp": { "projectId": "p", "projectGeneration": -1, "transitionEpoch": 0 }, "roots": [{ "rootId": "r" }] }),
        ] {
            assert_eq!(
                bind_workspace_notify(&bad).unwrap_err().code(),
                "schema-invalid"
            );
        }

        let session = bind_workspace_notify(&bound()).unwrap();
        for (action, expected) in [
            (1, Some("created")),
            (2, Some("deleted")),
            (3, Some("changed")),
            (4, Some("deleted")),
            (5, Some("created")),
            (IGNORED_BELOW_NOTIFY_ACTION, Some("ignored")),
            (OVERFLOW_NOTIFY_ACTION, Some("resync")),
            (99, None),
        ] {
            let path = if action == OVERFLOW_NOTIFY_ACTION {
                OVERFLOW_RELATIVE_PATH
            } else {
                "src/main.ts"
            };
            let got = session
                .classify("root-a", path, action)
                .unwrap()
                .map(|n| n.kind);
            assert_eq!(got.as_deref(), expected);
        }
        assert!(
            session
                .classify("root-b", "src/main.ts", 3)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            session
                .classify("root-a", "src/../x.ts", 3)
                .unwrap_err()
                .code(),
            "schema-invalid"
        );
        assert_eq!(
            relative_from_notify_name("src\\main.ts").unwrap(),
            "src/main.ts"
        );
        assert_eq!(
            relative_from_notify_name("src\\..\\x.ts")
                .unwrap_err()
                .code(),
            "schema-invalid"
        );
        assert_eq!(workspace_notify_event_name(), "workspace-notify-v2");
    }

    #[test]
    fn watch_lifecycle_generations_delivery_and_overflow_contract() {
        with_isolated_watches(|| {
            assert_eq!(apply_watch_workspace_notify(&bound()).unwrap(), 1);
            let gen2 = apply_watch_workspace_notify(&bound()).unwrap();
            assert_eq!(gen2, 2);

            // Stale generation is ignored; current generation delivers.
            assert!(
                deliver_workspace_notify_action("project-a", gen2 - 1, "root-a", "src/a.ts", 3)
                    .unwrap()
                    .is_none()
            );
            let notice =
                deliver_workspace_notify_action("project-a", gen2, "root-a", "src/a.ts", 1)
                    .unwrap()
                    .unwrap();
            assert_eq!(notice.kind, "created");

            // Stale conditional unwatch does not tear down newer generation.
            apply_unwatch_if_generation("project-a", gen2 - 1).unwrap();
            assert!(
                deliver_workspace_notify_action("project-a", gen2, "root-a", "src/a.ts", 3)
                    .unwrap()
                    .is_some()
            );

            // Unwatch stops delivery and preserves monotonic generation.
            apply_unwatch_workspace_notify(&json!({ "projectId": "project-a" })).unwrap();
            assert_eq!(
                deliver_workspace_notify_action("project-a", gen2, "root-a", "src/a.ts", 3)
                    .unwrap_err()
                    .code(),
                "notify-substituted"
            );
            assert_eq!(apply_watch_workspace_notify(&bound()).unwrap(), 3);
            apply_unwatch_workspace_notify(&json!({ "projectId": "project-a" })).unwrap();

            // 9th concurrent project watch overflows.
            for i in 0..8 {
                let req = json!({
                    "stamp": { "projectId": format!("project-{i}"), "projectGeneration": 1, "transitionEpoch": 1 },
                    "roots": [{ "rootId": "root-a" }]
                });
                apply_watch_workspace_notify(&req).unwrap();
            }
            assert_eq!(
                apply_watch_workspace_notify(&bound()).unwrap_err().code(),
                "notify-overflow"
            );
        });

        let missing = std::env::temp_dir().join("sage-notify-missing-root");
        assert_eq!(
            authenticate_workspace_notify_root(
                "project-a",
                "root-a",
                "project-b",
                std::env::temp_dir().as_path()
            )
            .unwrap_err()
            .code(),
            "notify-substituted"
        );
        assert_eq!(
            authenticate_workspace_notify_root("project-a", "root-a", "project-a", &missing)
                .unwrap_err()
                .code(),
            "notify-substituted"
        );
    }
}
