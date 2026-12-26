//! The merge, rebase, cherry-pick or revert that is in progress. One Git program names all the
//! marker paths, because each program takes long to start on Windows.
//! `REBASE_HEAD` is no marker: Git can leave it behind after a finished rebase.

use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};

use sage_workspace::Workspace;

const MAX_GIT_ADMIN_PATH_BYTES: usize = 32 * 1024;
const MARKERS: [&str; 5] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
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
    Ok(classify(markers_present(workspace).await?))
}

/// In [`MARKERS`] order.
pub(crate) async fn markers_present(workspace: &Workspace) -> AppResult<[bool; MARKERS.len()]> {
    let root = workspace.root().to_path_buf();
    let fast = tokio::task::spawn_blocking(move || -> AppResult<Option<[bool; MARKERS.len()]>> {
        let Some((git_dir, _)) = crate::change_stamp::git_dirs(&root) else {
            return Ok(None);
        };
        let mut present = [false; MARKERS.len()];
        for (slot, name) in present.iter_mut().zip(MARKERS) {
            *slot = match std::fs::symlink_metadata(git_dir.join(name)) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(error.into()),
            };
        }
        Ok(Some(present))
    })
    .await
    .map_err(|error| AppError::Io(std::io::Error::other(error)))??;
    if let Some(present) = fast {
        return Ok(present);
    }
    let mut present = [false; MARKERS.len()];
    for (slot, path) in present
        .iter_mut()
        .zip(admin_paths(workspace, MARKERS).await?)
    {
        *slot = match std::fs::symlink_metadata(path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
    }
    Ok(present)
}

pub(crate) async fn admin_paths<const N: usize>(
    workspace: &Workspace,
    names: [&str; N],
) -> AppResult<[PathBuf; N]> {
    let root = workspace.root().to_path_buf();
    if let Ok(Some((git_dir, _))) =
        tokio::task::spawn_blocking(move || crate::change_stamp::git_dirs(&root)).await
    {
        return Ok(names.map(|name| git_dir.join(name)));
    }
    let mut args = vec!["rev-parse", "--path-format=absolute"];
    args.extend(names.iter().flat_map(|name| ["--git-path", name]));
    let output = crate::workspace::run_git(workspace, &args, N * MAX_GIT_ADMIN_PATH_BYTES).await?;
    crate::ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Git administrative paths exceed their bounded contract".into(),
        ));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| AppError::Git("Git administrative path is not UTF-8".into()))?;
    let paths = text.lines().map(PathBuf::from).collect::<Vec<_>>();
    if !paths.iter().all(|path| path.is_absolute()) {
        return Err(AppError::Git(
            "Git returned a non-absolute administrative path".into(),
        ));
    }
    paths
        .try_into()
        .map_err(|_| AppError::Git("Git returned the wrong number of administrative paths".into()))
}

/// An operation counts
/// only when no other operation's marker is present too.
fn classify(present: [bool; MARKERS.len()]) -> InProgress {
    let [
        merge_head,
        cherry_pick_head,
        revert_head,
        rebase_merge,
        rebase_apply,
    ] = present;
    let rebase_dir = rebase_merge || rebase_apply;
    InProgress {
        merge: merge_head && !cherry_pick_head && !revert_head && !rebase_dir,
        rebase: rebase_dir && !merge_head && !cherry_pick_head && !revert_head,
        cherry_pick: cherry_pick_head && !merge_head && !revert_head && !rebase_dir,
        revert: revert_head && !merge_head && !cherry_pick_head && !rebase_dir,
    }
}
