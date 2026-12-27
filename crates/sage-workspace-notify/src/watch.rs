use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use super::{
    IGNORED_BELOW_NOTIFY_ACTION, OVERFLOW_NOTIFY_ACTION, WorkspaceNotifyError,
    WorkspaceNotifyNotice, apply_unwatch_if_generation,
    batch::{NoticeSink, WorkspaceNotifyBatch, spawn_notice_emitter},
    bounded_identifier,
    cancel::{ThreadCounter, WatchCancel},
    registry, reject, relative_path,
    relevance::{NoticeRelevance, Relevance, repository_state},
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::unix::spawn_folder_watch;
#[cfg(windows)]
use super::windows::spawn_folder_watch;

pub(super) enum WatchedFolder {
    Checkout,
    Git,
}

pub fn relative_from_notify_name(name: &str) -> Result<String, WorkspaceNotifyError> {
    let normalized = name.replace('\\', "/");
    if !relative_path(&normalized) {
        return Err(reject("schema-invalid"));
    }
    Ok(normalized)
}

pub fn authenticate_workspace_notify_root(
    bound_project_id: &str,
    bound_root_id: &str,
    record_project_id: &str,
    absolute_path: &Path,
) -> Result<PathBuf, WorkspaceNotifyError> {
    if !bounded_identifier(bound_project_id) || !bounded_identifier(bound_root_id) {
        return Err(reject("schema-invalid"));
    }
    if bound_project_id != record_project_id || !bounded_identifier(record_project_id) {
        return Err(reject("notify-substituted"));
    }
    let Ok(canonical) = absolute_path.canonicalize() else {
        return Err(reject("notify-substituted"));
    };
    if !canonical.is_dir() {
        return Err(reject("notify-substituted"));
    }
    Ok(canonical)
}

pub fn deliver_workspace_notify_action(
    project_id: &str,
    generation: u32,
    root_id: &str,
    relative: &str,
    action: u32,
) -> Result<Option<WorkspaceNotifyNotice>, WorkspaceNotifyError> {
    let mut registry = registry();
    let Some(watch) = registry.watches.get_mut(project_id) else {
        return Err(reject("notify-substituted"));
    };
    if watch.generation != generation || watch.cancel.is_cancelled() {
        return Ok(None);
    }
    watch.session.classify(root_id, relative, action)
}

/// The "changed" action Windows reports for the `.git` folder itself.
const GIT_FOLDER_CHANGED: u32 = 3;

/// Lost records always pass, and make the filter reload.
pub(super) fn root_delivery(
    project_id: String,
    generation: u32,
    root_id: String,
    root: &Path,
    cancel: Arc<WatchCancel>,
    sink: Arc<NoticeSink>,
) -> impl FnMut(String, u32) + Send + 'static {
    let mut relevance = NoticeRelevance::new(root);
    let root_path = root.to_path_buf();
    move |relative: String, action: u32| {
        if cancel.is_cancelled() {
            return;
        }
        // Git judges the original path, captured before Explorer folds it.
        let mut original = relative.clone();
        let moved = matches!(super::kind_for_action(action), Some("created" | "deleted"));
        let (relative, action, directory) = if action == OVERFLOW_NOTIFY_ACTION {
            relevance.forget();
            (relative, action, false)
        } else {
            match relevance.classify(&relative, action) {
                Relevance::Drop => return,
                Relevance::Keep => {
                    let directory = root_path.join(&relative).is_dir();
                    (relative, action, directory)
                }
                Relevance::Resync => (
                    super::OVERFLOW_RELATIVE_PATH.to_string(),
                    OVERFLOW_NOTIFY_ACTION,
                    false,
                ),
                Relevance::IgnoredBelow(folder) => (folder, IGNORED_BELOW_NOTIFY_ACTION, false),
                Relevance::GitRefs => {
                    original = ".git".to_string();
                    (original.clone(), GIT_FOLDER_CHANGED, true)
                }
            }
        };
        if let Ok(Some(notice)) =
            deliver_workspace_notify_action(&project_id, generation, &root_id, &relative, action)
        {
            sink.push_record(notice, &original, directory, moved);
        }
    }
}

fn git_delivery(
    project_id: String,
    generation: u32,
    root_id: String,
    sink: Arc<NoticeSink>,
) -> impl FnMut(String, u32) + Send + 'static {
    move |relative, action| {
        if (action == OVERFLOW_NOTIFY_ACTION || repository_state(&relative))
            && let Ok(Some(notice)) = deliver_workspace_notify_action(
                &project_id,
                generation,
                &root_id,
                ".git",
                GIT_FOLDER_CHANGED,
            )
        {
            sink.push_record(notice, ".git", true, false);
        }
    }
}

fn git_folders(root: &Path) -> BTreeSet<PathBuf> {
    let covered_by_checkout = |folder: &PathBuf| {
        cfg!(windows)
            && root
                .canonicalize()
                .is_ok_and(|root| folder.starts_with(root))
    };
    sage_git::change_stamp::git_dirs(root)
        .into_iter()
        .flat_map(|(checkout, common)| [checkout, common])
        .filter_map(|folder| folder.canonicalize().ok())
        .filter(|folder| !covered_by_checkout(folder))
        .collect()
}

pub fn is_watch_active(project_id: &str, generation: u32) -> bool {
    registry()
        .watches
        .get(project_id)
        .is_some_and(|watch| watch.generation == generation && !watch.cancel.is_cancelled())
}

pub fn is_watch_complete(project_id: &str, generation: u32) -> bool {
    registry().watches.get(project_id).is_some_and(|watch| {
        watch.generation == generation
            && !watch.cancel.is_cancelled()
            && !watch.incomplete.load(Ordering::Acquire)
    })
}

pub(super) fn workspace_notify_bound_roots(project_id: &str) -> Option<BTreeSet<String>> {
    registry()
        .watches
        .get(project_id)
        .map(|watch| watch.session.roots.clone())
}

pub(super) fn record_watch_roots(project_id: &str, generation: u32, paths: &[(String, PathBuf)]) {
    if let Some(watch) = registry().watches.get_mut(project_id)
        && watch.generation == generation
    {
        watch.root_paths = paths.iter().map(|(_, path)| path.clone()).collect();
    }
}

fn watch_control(
    project_id: &str,
    generation: u32,
) -> Option<(Arc<WatchCancel>, Arc<ThreadCounter>, Arc<AtomicBool>)> {
    registry().watches.get(project_id).and_then(|watch| {
        (watch.generation == generation).then(|| {
            (
                Arc::clone(&watch.cancel),
                Arc::clone(&watch.threads),
                Arc::clone(&watch.incomplete),
            )
        })
    })
}

pub(super) fn start_workspace_notify_watchers(
    project_id: &str,
    generation: u32,
    paths: Vec<(String, PathBuf)>,
    emit: impl Fn(WorkspaceNotifyBatch) + Send + Sync + 'static,
) -> Result<(), WorkspaceNotifyError> {
    let Some((cancel, threads, incomplete)) = watch_control(project_id, generation) else {
        return Err(reject("notify-substituted"));
    };
    let sink = Arc::new(NoticeSink::default());
    spawn_notice_emitter(
        Arc::clone(&sink),
        Arc::clone(&cancel),
        Arc::clone(&threads),
        paths.clone(),
        emit,
    )
    .map_err(|_| reject("notify-substituted"))?;
    for (root_id, path) in paths {
        for folder in git_folders(&path) {
            let _ = spawn_folder_watch(
                WatchedFolder::Git,
                folder,
                Arc::clone(&cancel),
                Arc::clone(&threads),
                None,
                git_delivery(
                    project_id.to_string(),
                    generation,
                    root_id.clone(),
                    Arc::clone(&sink),
                ),
                || {},
            );
        }
        let deliver = root_delivery(
            project_id.to_string(),
            generation,
            root_id,
            &path,
            Arc::clone(&cancel),
            Arc::clone(&sink),
        );
        let project_id = project_id.to_string();
        spawn_folder_watch(
            WatchedFolder::Checkout,
            path,
            Arc::clone(&cancel),
            Arc::clone(&threads),
            Some(Arc::clone(&incomplete)),
            deliver,
            move || {
                let _ = apply_unwatch_if_generation(&project_id, generation);
            },
        )?;
    }
    Ok(())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn spawn_folder_watch(
    _folder: WatchedFolder,
    _path: PathBuf,
    _cancel: Arc<WatchCancel>,
    _threads: Arc<ThreadCounter>,
    _incomplete: Option<Arc<AtomicBool>>,
    _deliver: impl FnMut(String, u32) + Send + 'static,
    _failed: impl FnOnce() + Send + 'static,
) -> Result<(), WorkspaceNotifyError> {
    Err(reject("notify-unavailable"))
}
