use sage_core::error::{AppError, AppResult};

use crate::budget;
use sage_workspace::Workspace;

const MAX_GIT_ABORT_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExclusiveSequence {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

pub(crate) fn admit_exclusive_sequence(
    merge: bool,
    rebase: bool,
    cherry_pick: bool,
    revert: bool,
) -> AppResult<ExclusiveSequence> {
    let kinds = [
        merge.then_some(ExclusiveSequence::Merge),
        rebase.then_some(ExclusiveSequence::Rebase),
        cherry_pick.then_some(ExclusiveSequence::CherryPick),
        revert.then_some(ExclusiveSequence::Revert),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    match kinds.as_slice() {
        [kind] => Ok(*kind),
        [] => Err(AppError::InvalidRequest(
            "Git abort requires an in-progress merge, rebase, cherry-pick, or revert".into(),
        )),
        _ => Err(AppError::InvalidRequest(
            "Git abort requires exactly one in-progress merge, rebase, cherry-pick, or revert"
                .into(),
        )),
    }
}

fn abort_args(kind: ExclusiveSequence) -> &'static [&'static str] {
    match kind {
        ExclusiveSequence::Merge => &["merge", "--abort"],
        ExclusiveSequence::Rebase => &["rebase", "--abort"],
        ExclusiveSequence::CherryPick => &["cherry-pick", "--abort"],
        ExclusiveSequence::Revert => &["revert", "--abort"],
    }
}

pub async fn abort_in_progress(workspace: &Workspace) -> AppResult<()> {
    abort_in_progress_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(budget::UNTIL_DONE),
    )
    .await
}

pub(crate) async fn abort_in_progress_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git abort requires a Project root that equals the repository top level".into(),
        ));
    }
    let kind = admit_exclusive_sequence(
        crate::conflict::merge_in_progress(workspace).await?,
        crate::conflict::rebase_in_progress(workspace).await?,
        crate::conflict::cherry_pick_in_progress(workspace).await?,
        crate::conflict::revert_in_progress(workspace).await?,
    )?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        abort_args(kind),
        MAX_GIT_ABORT_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)?;
    Ok(())
}
