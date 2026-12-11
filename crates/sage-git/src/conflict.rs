use sage_core::error::{AppError, AppResult};

use sage_domain::{
    file_operations::GitFileMutationAction, repository::FileChange, resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::sequence_continue::{Sequence, continue_sequence};
pub(crate) use crate::sequence_continue::{
    admin_marker_exists, cherry_pick_in_progress, merge_in_progress, rebase_in_progress,
    revert_in_progress,
};

const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConflictSide {
    Ours,
    Theirs,
}

pub(crate) fn admit_conflict_resolution(
    change: &FileChange,
    action: GitFileMutationAction,
) -> AppResult<ConflictSide> {
    let side = match action {
        GitFileMutationAction::KeepOurs => ConflictSide::Ours,
        GitFileMutationAction::KeepTheirs => ConflictSide::Theirs,
        _ => {
            return Err(AppError::InvalidRequest(
                "conflict resolution requires Keep ours or Keep theirs".into(),
            ));
        }
    };
    if change.index_status != "conflicted" && change.worktree_status != "conflicted" {
        return Err(AppError::InvalidRequest(
            "conflict resolution requires a conflicted file".into(),
        ));
    }
    if change.original_resource.is_some() {
        return Err(AppError::InvalidRequest(
            "renamed conflicted files require the later merge workflow".into(),
        ));
    }
    Ok(side)
}

pub(crate) async fn resolve_conflicted_file(
    workspace: &Workspace,
    resource: &ResourceRef,
    change: &FileChange,
    action: GitFileMutationAction,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    let side = admit_conflict_resolution(change, action)?;
    require_in_progress_merge(workspace).await?;
    let flag = match side {
        ConflictSide::Ours => "--ours",
        ConflictSide::Theirs => "--theirs",
    };
    let checkout = crate::cli::run_git_with_policy(
        workspace.root(),
        &["checkout", flag, "--", resource.relative_path.as_str()],
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy.clone(),
    )
    .await?;
    crate::ensure_success(&checkout)?;
    let add = crate::cli::run_git_with_policy(
        workspace.root(),
        &["add", "--", resource.relative_path.as_str()],
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&add)
}

pub async fn continue_rebase(workspace: &Workspace) -> AppResult<()> {
    continue_rebase_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(crate::budget::MUTATION),
    )
    .await
}

pub(crate) async fn continue_rebase_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    continue_sequence(workspace, Sequence::Rebase, process_policy).await
}

pub async fn continue_cherry_pick(workspace: &Workspace) -> AppResult<()> {
    continue_cherry_pick_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(crate::budget::MUTATION),
    )
    .await
}

pub(crate) async fn continue_cherry_pick_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    continue_sequence(workspace, Sequence::CherryPick, process_policy).await
}

async fn require_in_progress_merge(workspace: &Workspace) -> AppResult<()> {
    if merge_in_progress(workspace).await?
        || rebase_in_progress(workspace).await?
        || cherry_pick_in_progress(workspace).await?
        || revert_in_progress(workspace).await?
    {
        return Ok(());
    }
    Err(AppError::InvalidRequest(
        "Keep ours and Keep theirs require an in-progress merge, rebase, cherry-pick, or revert"
            .into(),
    ))
}
