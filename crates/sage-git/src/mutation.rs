use sage_core::error::{AppError, AppResult};

use crate::budget;
use sage_domain::{
    file_operations::GitFileMutationAction, repository::FileChange, resource::ResourceRef,
};
use sage_workspace::Workspace;
use std::time::Duration;

const MAX_GIT_ROOT_ID_BYTES: usize = 512;
const MAX_GIT_RESOURCE_PATH_BYTES: usize = 4 * 1024;
const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn mutate_file(
    workspace: &Workspace,
    resource: &ResourceRef,
    action: GitFileMutationAction,
) -> AppResult<()> {
    mutate_file_with_timeout(workspace, resource, action, budget::mutation(action)).await
}

pub(crate) async fn mutate_file_with_timeout(
    workspace: &Workspace,
    resource: &ResourceRef,
    action: GitFileMutationAction,
    mutation_timeout: Duration,
) -> AppResult<()> {
    mutate_file_with_process_policy(
        workspace,
        resource,
        action,
        crate::GitProcessPolicy::mutation(mutation_timeout),
    )
    .await
}

pub async fn mutate_file_with_process_policy(
    workspace: &Workspace,
    resource: &ResourceRef,
    action: GitFileMutationAction,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    validate_resource_identity(workspace, resource)?;
    let projected = crate::status::status_without_index_refresh(workspace).await?;
    if projected.state != "repository" {
        return Err(AppError::InvalidRequest(
            "Git mutations require a Project root that equals the repository top level".into(),
        ));
    }
    let mut changes = projected
        .changes
        .iter()
        .filter(|change| change.resource == *resource)
        .peekable();
    if matches!(
        action,
        GitFileMutationAction::KeepOurs
            | GitFileMutationAction::KeepTheirs
            | GitFileMutationAction::MarkResolved
    ) {
        let change = changes
            .next()
            .ok_or_else(crate::conflict::no_conflict_any_more)?;
        return crate::conflict::resolve_conflicted_file(workspace, change, action, process_policy)
            .await;
    }
    let everything = if changes.peek().is_none() && projected.changes_overflowed {
        crate::status::all_changes(workspace).await?
    } else {
        Vec::new()
    };
    let hidden = everything
        .iter()
        .filter(|change| change.resource == *resource);
    let paths = changes
        .chain(hidden)
        .map(|change| mutation_paths(workspace, change, action))
        .collect::<AppResult<Vec<_>>>()?
        .concat();
    if paths.is_empty() {
        return Ok(());
    }
    if action == GitFileMutationAction::Stage {
        crate::filters::refuse_filtered_files(workspace, &paths).await?;
    }
    let arguments = path_mutation_arguments(workspace, &paths, action).await?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &arguments,
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}

pub(crate) fn is_submodule(workspace: &Workspace, change: &FileChange) -> bool {
    change.worktree_status == "modified"
        && workspace
            .root()
            .join(&change.resource.relative_path)
            .symlink_metadata()
            .is_ok_and(|found| found.is_dir())
}

const HAS_CONFLICT: &str = "This file has a conflict. Resolve it first.";

/// Empty when the file already is as `action` would leave it, because the list that a person sees
/// can be older than the folder.
pub(crate) fn mutation_paths(
    workspace: &Workspace,
    change: &FileChange,
    action: GitFileMutationAction,
) -> AppResult<Vec<String>> {
    if crate::parse::is_conflicted(change) {
        return Err(AppError::InvalidRequest(HAS_CONFLICT.into()));
    }
    let mut paths = vec![change.resource.relative_path.clone()];
    // The old name of a staged rename has already left the index, and `git add` refuses it.
    let is_renamed_in_folder = matches!(change.worktree_status.as_str(), "renamed" | "copied");
    if let Some(original) = &change.original_resource
        && (action != GitFileMutationAction::Stage || is_renamed_in_folder)
    {
        validate_resource_identity(workspace, original)?;
        paths.push(original.relative_path.clone());
    }
    match action {
        GitFileMutationAction::Stage => {
            if change.worktree_status == "unchanged" {
                return Ok(Vec::new());
            }
            if change.worktree_status == "unknown" {
                return Err(AppError::InvalidRequest(
                    "resource has no worktree change to stage".into(),
                ));
            }
        }
        GitFileMutationAction::Unstage => {
            if change.index_status == "unchanged" {
                return Ok(Vec::new());
            }
            if change.index_status == "unknown" {
                return Err(AppError::InvalidRequest(
                    "resource has no index change to unstage".into(),
                ));
            }
        }
        GitFileMutationAction::Discard => {
            if change.worktree_status == "unchanged" {
                return Ok(Vec::new());
            }
            if is_submodule(workspace, change) {
                return Err(AppError::InvalidRequest(format!(
                    "“{}” is a submodule. Check out the commit you want in its own folder.",
                    change.resource.relative_path
                )));
            }
            if !matches!(
                change.worktree_status.as_str(),
                "modified" | "typeChanged" | "deleted"
            ) || change.index_status == "renamed"
                || change.index_status == "copied"
                || change.original_resource.is_some()
            {
                return Err(AppError::InvalidRequest(
                    "resource worktree change cannot be safely discarded".into(),
                ));
            }
        }
        GitFileMutationAction::KeepOurs
        | GitFileMutationAction::KeepTheirs
        | GitFileMutationAction::MarkResolved => {
            return Err(AppError::InvalidRequest(HAS_CONFLICT.into()));
        }
    }
    Ok(paths)
}

pub(crate) async fn path_mutation_arguments<'a>(
    workspace: &Workspace,
    paths: &'a [String],
    action: GitFileMutationAction,
) -> AppResult<Vec<&'a str>> {
    let mut arguments = match action {
        GitFileMutationAction::Stage => vec!["add", "--"],
        GitFileMutationAction::Unstage => {
            let head = crate::run_git(
                workspace.root(),
                &["rev-parse", "--verify", "--quiet", "HEAD"],
                256,
            )
            .await?;
            if head.succeeded() {
                vec!["restore", "--staged", "--"]
            } else if head.exit_code() == Some(1) {
                vec!["rm", "--cached", "-f", "--"]
            } else {
                crate::ensure_success(&head)?;
                unreachable!("nonzero Git exit was rejected")
            }
        }
        GitFileMutationAction::Discard => vec!["restore", "--worktree", "--"],
        _ => {
            return Err(AppError::InvalidRequest(HAS_CONFLICT.into()));
        }
    };
    arguments.extend(paths.iter().map(String::as_str));
    Ok(arguments)
}

pub(crate) fn validate_resource_identity(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<()> {
    let root_id_bytes = resource.root_id.len();
    let path_bytes = resource.relative_path.len();
    if root_id_bytes == 0
        || root_id_bytes > MAX_GIT_ROOT_ID_BYTES
        || path_bytes == 0
        || path_bytes > MAX_GIT_RESOURCE_PATH_BYTES
    {
        return Err(AppError::InvalidRequest(
            "Git mutation resource identity exceeds its bounded contract".into(),
        ));
    }
    if resource.relative_path.contains('\\') {
        return Err(AppError::InvalidRequest(format!(
            "“{}” has a “\\” in its name, which Sage can't use. Use Git itself for it.",
            resource.relative_path
        )));
    }
    let canonical = workspace.git_resource_identity(resource)?;
    if canonical != *resource {
        return Err(AppError::InvalidRequest(
            "Git mutation requires the canonical root-qualified resource identity".into(),
        ));
    }
    Ok(())
}
