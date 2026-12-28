use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{
    GitOutput,
    in_progress::{admin_paths, in_progress},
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

    fn unfinished_commit(self) -> &'static str {
        match self {
            Self::Rebase | Self::CherryPick => "CHERRY_PICK_HEAD",
            Self::Revert => "REVERT_HEAD",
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
    if has_conflicts(workspace).await? {
        return refuse("requires resolved conflicts".into());
    }
    if sequence == Sequence::Rebase {
        let unstaged = crate::workspace::run_git(workspace, &["diff", "--quiet"], 1).await?;
        if unstaged.exit_code() == Some(1) {
            return refuse(
                "requires that all changes are staged. Stage or discard the others first".into(),
            );
        }
        crate::ensure_success(&unstaged)?;
    }
    Ok(())
}

pub(crate) async fn continue_sequence(
    workspace: &Workspace,
    sequence: Sequence,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    precheck_sequence_continue(workspace, sequence).await?;
    if is_signed(workspace, sequence).await? {
        return Err(AppError::InvalidRequest(format!(
            "This {command} was started with commit signing, which Sage does not do. Finish it in a terminal.",
            command = sequence.command()
        )));
    }
    let output = run_sequence(workspace, sequence, "--continue", process_policy.clone()).await?;
    if output.succeeded() {
        return Ok(());
    }
    if has_nothing_to_commit(workspace, sequence).await? {
        let skipped = run_sequence(workspace, sequence, "--skip", process_policy).await?;
        return next_step(workspace, &skipped).await;
    }
    next_step(workspace, &output).await
}

async fn next_step(workspace: &Workspace, output: &GitOutput) -> AppResult<()> {
    if !output.succeeded() && has_conflicts(workspace).await? {
        return Err(AppError::InvalidRequest(
            "The next commit has conflicts too. Resolve them, then continue.".into(),
        ));
    }
    crate::ensure_success(output)
}

async fn has_nothing_to_commit(workspace: &Workspace, sequence: Sequence) -> AppResult<bool> {
    let [unfinished] = admin_paths(workspace, [sequence.unfinished_commit()]).await?;
    if !unfinished.exists() || has_conflicts(workspace).await? {
        return Ok(false);
    }
    let staged = crate::workspace::run_git(workspace, &["diff", "--cached", "--quiet"], 1).await?;
    if staged.exit_code() == Some(1) {
        return Ok(false);
    }
    crate::ensure_success(&staged).map(|()| true)
}

async fn has_conflicts(workspace: &Workspace) -> AppResult<bool> {
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    Ok(!unmerged.stdout.is_empty() || unmerged.stdout_truncated)
}

async fn is_signed(workspace: &Workspace, sequence: Sequence) -> AppResult<bool> {
    let [merge, apply, options] = admin_paths(
        workspace,
        [
            "rebase-merge/gpg_sign_opt",
            "rebase-apply/gpg_sign_opt",
            "sequencer/opts",
        ],
    )
    .await?;
    let read = |path| std::fs::read_to_string(path).unwrap_or_default();
    Ok(match sequence {
        Sequence::Rebase => [merge, apply]
            .into_iter()
            .any(|path| !read(path).trim().is_empty()),
        Sequence::CherryPick | Sequence::Revert => read(options)
            .lines()
            .any(|line| line.trim_start().starts_with("gpg-sign")),
    })
}

async fn run_sequence(
    workspace: &Workspace,
    sequence: Sequence,
    step: &str,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<GitOutput> {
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
    .chain([sequence.command(), step])
    .collect::<Vec<_>>();
    crate::cli::run_git_with_policy(
        workspace.root(),
        &arguments,
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await
}
