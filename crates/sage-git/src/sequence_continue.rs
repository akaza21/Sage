use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

const MAX_GIT_ADMIN_PATH_BYTES: usize = 32 * 1024;
const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;
const NOOP_GIT_EDITOR: &str = ":";

async fn exclusive_admin_markers(
    workspace: &Workspace,
    required: &[&str],
    forbidden: &[&str],
) -> AppResult<bool> {
    let mut any_required = false;
    for marker in required {
        if admin_marker_exists(workspace, marker).await? {
            any_required = true;
        }
    }
    if !any_required {
        return Ok(false);
    }
    for marker in forbidden {
        if admin_marker_exists(workspace, marker).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) async fn merge_in_progress(workspace: &Workspace) -> AppResult<bool> {
    exclusive_admin_markers(
        workspace,
        &["MERGE_HEAD"],
        &[
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
            "rebase-merge",
            "rebase-apply",
        ],
    )
    .await
}

pub(crate) async fn rebase_in_progress(workspace: &Workspace) -> AppResult<bool> {
    exclusive_admin_markers(
        workspace,
        &["rebase-merge", "rebase-apply"],
        &["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"],
    )
    .await
}

pub(crate) async fn cherry_pick_in_progress(workspace: &Workspace) -> AppResult<bool> {
    exclusive_admin_markers(
        workspace,
        &["CHERRY_PICK_HEAD"],
        &[
            "MERGE_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
            "rebase-merge",
            "rebase-apply",
        ],
    )
    .await
}

pub(crate) async fn revert_in_progress(workspace: &Workspace) -> AppResult<bool> {
    exclusive_admin_markers(
        workspace,
        &["REVERT_HEAD"],
        &[
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REBASE_HEAD",
            "rebase-merge",
            "rebase-apply",
        ],
    )
    .await
}

pub(crate) async fn admin_path(workspace: &Workspace, marker: &str) -> AppResult<PathBuf> {
    let output = crate::workspace::run_git(
        workspace,
        &["rev-parse", "--path-format=absolute", "--git-path", marker],
        MAX_GIT_ADMIN_PATH_BYTES + 2,
    )
    .await?;
    crate::ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Git administrative path exceeds its bounded contract".into(),
        ));
    }
    let path = std::str::from_utf8(&output.stdout)
        .map_err(|_| AppError::Git("Git administrative path is not UTF-8".into()))?
        .trim_end_matches(['\r', '\n']);
    if path.is_empty() || path.contains(['\r', '\n', '\0']) {
        return Err(AppError::Git(
            "Git returned an invalid administrative path".into(),
        ));
    }
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(AppError::Git(
            "Git returned a non-absolute administrative path".into(),
        ));
    }
    Ok(path)
}

pub(crate) async fn admin_marker_exists(workspace: &Workspace, marker: &str) -> AppResult<bool> {
    match std::fs::symlink_metadata(admin_path(workspace, marker).await?) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sequence {
    Rebase,
    CherryPick,
    Revert,
}

impl Sequence {
    fn command(self) -> &'static str {
        match self {
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    fn blockers(self) -> &'static str {
        match self {
            Self::Rebase => "merge",
            Self::CherryPick => "merge or rebase",
            Self::Revert => "merge, rebase, or cherry-pick",
        }
    }

    async fn in_progress(self, workspace: &Workspace) -> AppResult<bool> {
        match self {
            Self::Rebase => rebase_in_progress(workspace).await,
            Self::CherryPick => cherry_pick_in_progress(workspace).await,
            Self::Revert => revert_in_progress(workspace).await,
        }
    }

    async fn blocked(self, workspace: &Workspace) -> AppResult<bool> {
        if merge_in_progress(workspace).await? {
            return Ok(true);
        }
        Ok(match self {
            Self::Rebase => false,
            Self::CherryPick => rebase_in_progress(workspace).await?,
            Self::Revert => {
                rebase_in_progress(workspace).await? || cherry_pick_in_progress(workspace).await?
            }
        })
    }
}

pub(crate) async fn precheck_sequence_continue(
    workspace: &Workspace,
    sequence: Sequence,
) -> AppResult<()> {
    let command = sequence.command();
    let refuse = |reason: String| {
        Err(AppError::InvalidRequest(format!(
            "Continue {command} {reason}"
        )))
    };
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return refuse("requires a Project root that equals the repository top level".into());
    }
    if !sequence.in_progress(workspace).await? {
        return refuse(format!("requires an in-progress {command}"));
    }
    if sequence.blocked(workspace).await? {
        return refuse(format!(
            "cannot run during an in-progress {}",
            sequence.blockers()
        ));
    }
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return refuse("requires resolved conflicts".into());
    }
    Ok(())
}

pub(crate) async fn continue_sequence(
    workspace: &Workspace,
    sequence: Sequence,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    precheck_sequence_continue(workspace, sequence).await?;
    let editor = format!("core.editor={NOOP_GIT_EDITOR}");
    let sequence_editor = format!("sequence.editor={NOOP_GIT_EDITOR}");
    let identity = crate::identity::overrides(workspace.root()).await?;
    let arguments = [
        editor.as_str(),
        sequence_editor.as_str(),
        "commit.gpgSign=false",
    ]
    .into_iter()
    .chain(identity.iter().map(String::as_str))
    .flat_map(|setting| ["-c", setting])
    .chain([sequence.command(), "--continue"])
    .collect::<Vec<_>>();
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &arguments,
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}
