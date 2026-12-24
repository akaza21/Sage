use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::in_progress::in_progress;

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

    async fn in_progress(self, workspace: &Workspace) -> AppResult<bool> {
        let found = in_progress(workspace).await?;
        Ok(match self {
            Self::Rebase => found.rebase,
            Self::CherryPick => found.cherry_pick,
            Self::Revert => found.revert,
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
