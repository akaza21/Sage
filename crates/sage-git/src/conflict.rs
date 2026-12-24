use std::{
    fs::File,
    io::{BufRead as _, BufReader},
    path::Path,
};

use sage_core::error::{AppError, AppResult};

use sage_domain::{
    file_operations::GitFileMutationAction, repository::FileChange, resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::sequence_continue::{Sequence, continue_sequence};
pub(crate) use crate::sequence_continue::{
    admin_marker_exists, admin_path, cherry_pick_in_progress, merge_in_progress,
    rebase_in_progress, revert_in_progress,
};

const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;

/// Whether the action would replace text written by hand, or accept a file that still has conflict marks.
pub async fn needs_question(
    workspace: &Workspace,
    resource: &ResourceRef,
    action: GitFileMutationAction,
) -> AppResult<bool> {
    crate::mutation::validate_resource_identity(workspace, resource)?;
    let path = resource.relative_path.as_str();
    let file = workspace.root().join(path);
    if !std::fs::symlink_metadata(&file).is_ok_and(|found| found.is_file()) {
        return Ok(false);
    }
    if action == GitFileMutationAction::MarkResolved {
        return has_conflict_marks(&file);
    }
    let as_git_wrote_it = ["diff", "--quiet", "--no-ext-diff", "AUTO_MERGE", "--", path];
    let output = crate::run_git(
        workspace.root(),
        &as_git_wrote_it,
        MAX_GIT_MUTATION_OUTPUT_BYTES,
    )
    .await?;
    Ok(!output.succeeded())
}

fn has_conflict_marks(file: &Path) -> AppResult<bool> {
    for line in BufReader::new(File::open(file)?).split(b'\n') {
        let line = line?;
        if line.starts_with(b"<<<<<<< ") || line.starts_with(b">>>>>>> ") {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) async fn resolve_conflicted_file(
    workspace: &Workspace,
    change: &FileChange,
    action: GitFileMutationAction,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    let path = change.resource.relative_path.as_str();
    let sides = change.blob_hash.as_deref().unwrap_or_default();
    let (flag, side) = match action {
        _ if change.index_status != "conflicted" => {
            return Err(AppError::InvalidRequest(
                "This file has no conflict any more".into(),
            ));
        }
        GitFileMutationAction::KeepOurs => ("--ours", sides.split(':').nth(1)),
        GitFileMutationAction::KeepTheirs => ("--theirs", sides.split(':').nth(2)),
        _ => {
            crate::filters::refuse_filtered_files(workspace, &[path.to_owned()]).await?;
            return run(workspace, &["add", "--", path], process_policy).await;
        }
    };
    if side.is_some_and(|hash| hash.bytes().all(|digit| digit == b'0')) {
        return run(workspace, &["rm", "-qf", "--", path], process_policy).await;
    }
    run(
        workspace,
        &["checkout", flag, "--", path],
        process_policy.clone(),
    )
    .await?;
    run(workspace, &["add", "--", path], process_policy).await
}

async fn run(
    workspace: &Workspace,
    arguments: &[&str],
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        arguments,
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}

pub async fn continue_rebase(workspace: &Workspace) -> AppResult<()> {
    continue_rebase_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(crate::budget::UNTIL_DONE),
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
        crate::GitProcessPolicy::mutation(crate::budget::UNTIL_DONE),
    )
    .await
}

pub(crate) async fn continue_cherry_pick_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    continue_sequence(workspace, Sequence::CherryPick, process_policy).await
}
