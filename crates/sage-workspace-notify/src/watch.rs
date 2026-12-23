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
    bounded_identifier, registry, reject, relative_path,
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
    if watch.generation != generation || watch.cancelled.load(Ordering::Acquire) {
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
    cancelled: Arc<AtomicBool>,
    sink: Arc<NoticeSink>,
) -> impl FnMut(String, u32) + Send + 'static {
    let excludes = super::git_relevance::start_explorer_excludes(root, Arc::clone(&cancelled));
    let mut relevance = NoticeRelevance::new(root);
    let root_path = root.to_path_buf();
    move |relative: String, action: u32| {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        // Config may arrive after early records; those already delivered
        // ordinary listing notices. Reset folded decisions for later records.
        if let Ok(excludes) = excludes.try_recv() {
            relevance = NoticeRelevance::new(&root_path).with_excludes(excludes);
        }
        // Git judges the original path, captured before Explorer folds it.
        let mut original = relative.clone();
        let directory = root_path.join(&relative).is_dir();
        let moved = matches!(super::kind_for_action(action), Some("created" | "deleted"));
        let (relative, action) = if action == OVERFLOW_NOTIFY_ACTION {
            relevance.forget();
            (relative, action)
        } else {
            match relevance.classify(&relative, action) {
                Relevance::Keep => (relative, action),
                Relevance::Drop => return,
                Relevance::Resync => (
                    super::OVERFLOW_RELATIVE_PATH.to_string(),
                    OVERFLOW_NOTIFY_ACTION,
                ),
                Relevance::IgnoredBelow(folder) => (folder, IGNORED_BELOW_NOTIFY_ACTION),
                Relevance::GitRefs => {
                    original = ".git".to_string();
                    (original.clone(), GIT_FOLDER_CHANGED)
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

pub(super) fn workspace_notify_bound_roots(project_id: &str) -> Option<BTreeSet<String>> {
    registry()
        .watches
        .get(project_id)
        .map(|watch| watch.session.roots.clone())
}

fn watch_cancel_flag(project_id: &str, generation: u32) -> Option<Arc<AtomicBool>> {
    registry()
        .watches
        .get(project_id)
        .and_then(|watch| (watch.generation == generation).then(|| Arc::clone(&watch.cancelled)))
}

pub(super) fn start_workspace_notify_watchers(
    project_id: &str,
    generation: u32,
    paths: Vec<(String, PathBuf)>,
    emit: impl Fn(WorkspaceNotifyBatch) + Send + Sync + 'static,
) -> Result<(), WorkspaceNotifyError> {
    let Some(cancelled) = watch_cancel_flag(project_id, generation) else {
        return Err(reject("notify-substituted"));
    };
    let sink = Arc::new(NoticeSink::default());
    spawn_notice_emitter(
        Arc::clone(&sink),
        Arc::clone(&cancelled),
        paths.clone(),
        emit,
    )
    .map_err(|_| reject("notify-substituted"))?;
    for (root_id, path) in paths {
        for folder in git_folders(&path) {
            let _ = spawn_folder_watch(
                WatchedFolder::Git,
                folder,
                Arc::clone(&cancelled),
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
            Arc::clone(&cancelled),
            Arc::clone(&sink),
        );
        let project_id = project_id.to_string();
        spawn_folder_watch(
            WatchedFolder::Checkout,
            path,
            Arc::clone(&cancelled),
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
    _cancelled: Arc<AtomicBool>,
    _deliver: impl FnMut(String, u32) + Send + 'static,
    _failed: impl FnOnce() + Send + 'static,
) -> Result<(), WorkspaceNotifyError> {
    Err(reject("notify-unavailable"))
}
