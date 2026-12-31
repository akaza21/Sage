use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use sage_domain::repository::RootRepositoryStatus;
use sage_workspace::Workspace;
use tokio::sync::Semaphore;

use crate::status::{status_fast_no_index_refresh, status_no_index_refresh_coalesced};
use crate::status_coalesce::DeferredStatusWork;

pub const CHILD_REPOSITORY_STATE: &str = "childRepository";
pub const MAX_CHILD_REPOS: usize = 16;
const MAX_SCAN_ENTRIES: usize = 1024;

pub(crate) type StagedChild = (
    RootRepositoryStatus,
    Option<(Workspace, String, DeferredStatusWork)>,
);

/// Splits a discovered child repo's `root_id` into `(parent_root_id, child_folder)`.
pub fn parse_child_root_id(root_id: &str) -> Option<(&str, &str)> {
    root_id
        .rsplit_once('/')
        .filter(|(p, c)| !p.is_empty() && !c.is_empty())
}

pub fn discover_child_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let (Ok(canon), Ok(entries)) = (root.canonicalize(), std::fs::read_dir(root)) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .take(MAX_SCAN_ENTRIES)
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            let name =
                (ft.is_dir() && !ft.is_symlink()).then(|| e.file_name().into_string().ok())??;
            if name.starts_with('.') || name == "node_modules" {
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs.into_iter()
        .filter(|(_, path)| {
            std::fs::symlink_metadata(path.join(".git")).is_ok()
                && path.canonicalize().is_ok_and(|p| p.starts_with(&canon))
        })
        .take(MAX_CHILD_REPOS)
        .collect()
}

fn format_child_status(
    mut st: RootRepositoryStatus,
    parent_id: &str,
    name: &str,
) -> RootRepositoryStatus {
    st.state = CHILD_REPOSITORY_STATE.into();
    st.branches.clear();
    st.recent_commits.clear();
    st.message = Some(format!(
        "Child repository in {name}. Open this folder directly for full Source Control actions."
    ));
    for ch in &mut st.changes {
        for r in std::iter::once(&mut ch.resource).chain(&mut ch.original_resource) {
            r.root_id = parent_id.to_owned();
            r.relative_path = format!("{name}/{}", r.relative_path);
        }
    }
    st
}

pub(crate) async fn discover_child_statuses(
    parent: &Workspace,
    semaphore: &Arc<Semaphore>,
) -> Vec<RootRepositoryStatus> {
    let root_path = parent.root().to_path_buf();
    let dirs = tokio::task::spawn_blocking(move || discover_child_dirs(&root_path))
        .await
        .unwrap_or_default();
    let (parent_id, project_id) = (parent.root_id().to_owned(), parent.project_id().to_owned());
    let mut tasks = Vec::with_capacity(dirs.len());
    for (name, path) in dirs {
        let Ok(ws) = Workspace::open(&project_id, &format!("{parent_id}/{name}"), &path) else {
            continue;
        };
        let (sem, pid) = (Arc::clone(semaphore), parent_id.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let st = status_no_index_refresh_coalesced(&ws)
                .await
                .ok()
                .filter(|s| s.state == "repository")?;
            Some(format_child_status(st, &pid, &name))
        }));
    }
    let mut out = Vec::with_capacity(tasks.len());
    for task in tasks {
        if let Ok(Some(st)) = task.await {
            out.push(st);
        }
    }
    out
}

pub(crate) async fn discover_child_statuses_staged(
    parent: &Workspace,
    semaphore: &Arc<Semaphore>,
) -> Vec<StagedChild> {
    let root_path = parent.root().to_path_buf();
    let dirs = tokio::task::spawn_blocking(move || discover_child_dirs(&root_path))
        .await
        .unwrap_or_default();
    let (parent_id, project_id) = (parent.root_id().to_owned(), parent.project_id().to_owned());
    let mut tasks = Vec::with_capacity(dirs.len());
    for (name, path) in dirs {
        let Ok(ws) = Workspace::open(&project_id, &format!("{parent_id}/{name}"), &path) else {
            continue;
        };
        let (sem, pid) = (Arc::clone(semaphore), parent_id.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let fast = status_fast_no_index_refresh(&ws).await.ok()?;
            if fast.status.state != "repository" {
                return None;
            }
            let st = format_child_status(fast.status, &pid, &name);
            Some((st, fast.deferred.map(|work| (ws, name, work))))
        }));
    }
    let mut out = Vec::with_capacity(tasks.len());
    for task in tasks {
        if let Ok(Some(staged)) = task.await {
            out.push(staged);
        }
    }
    out
}
