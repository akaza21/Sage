//! Matches `conflict::{merge,rebase,cherry_pick,revert}_in_progress`,
//! which ask Git for each marker path separately; the status refresh runs
//! this instead so it spawns one process, not five or more.

use std::path::Path;

use sage_core::error::{AppError, AppResult};

use sage_workspace::Workspace;

const MAX_GIT_ADMIN_PATHS_BYTES: usize = MARKERS.len() * 32 * 1024;
const MARKERS: [&str; 6] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "rebase-merge",
    "rebase-apply",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct InProgress {
    pub(crate) merge: bool,
    pub(crate) rebase: bool,
    pub(crate) cherry_pick: bool,
    pub(crate) revert: bool,
}

pub(crate) async fn in_progress(workspace: &Workspace) -> AppResult<InProgress> {
    let mut args = vec!["rev-parse", "--path-format=absolute"];
    for marker in MARKERS {
        args.extend(["--git-path", marker]);
    }
    let output = crate::workspace::run_git(workspace, &args, MAX_GIT_ADMIN_PATHS_BYTES + 2).await?;
    crate::ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Git administrative paths exceed their bounded contract".into(),
        ));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| AppError::Git("Git administrative path is not UTF-8".into()))?;
    let paths = text.lines().collect::<Vec<_>>();
    if paths.len() != MARKERS.len() {
        return Err(AppError::Git(
            "Git returned the wrong number of administrative paths".into(),
        ));
    }
    let mut present = [false; MARKERS.len()];
    for (slot, path) in present.iter_mut().zip(paths) {
        *slot = marker_exists(path.trim_end_matches('\r'))?;
    }
    Ok(classify(present))
}

fn marker_exists(path: &str) -> AppResult<bool> {
    if path.is_empty() || path.contains('\0') {
        return Err(AppError::Git(
            "Git returned an invalid administrative path".into(),
        ));
    }
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(AppError::Git(
            "Git returned a non-absolute administrative path".into(),
        ));
    }
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The same exclusive rules as `conflict`: an operation counts
/// only when no other operation's marker is present too.
fn classify(present: [bool; 6]) -> InProgress {
    let [
        merge_head,
        cherry_pick_head,
        revert_head,
        rebase_head,
        rebase_merge,
        rebase_apply,
    ] = present;
    let rebase_dir = rebase_merge || rebase_apply;
    InProgress {
        merge: merge_head && !cherry_pick_head && !revert_head && !rebase_head && !rebase_dir,
        rebase: rebase_dir && !merge_head && !cherry_pick_head && !revert_head,
        cherry_pick: cherry_pick_head && !merge_head && !revert_head && !rebase_head && !rebase_dir,
        revert: revert_head && !merge_head && !cherry_pick_head && !rebase_head && !rebase_dir,
    }
}
