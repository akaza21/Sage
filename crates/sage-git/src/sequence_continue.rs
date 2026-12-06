use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::conflict::{
    cherry_pick_in_progress, merge_in_progress, rebase_in_progress, revert_in_progress,
};

const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;
const NOOP_GIT_EDITOR: &str = ":";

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
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &[
            "-c",
            editor.as_str(),
            "-c",
            sequence_editor.as_str(),
            "-c",
            "commit.gpgSign=false",
            sequence.command(),
            "--continue",
        ],
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}
