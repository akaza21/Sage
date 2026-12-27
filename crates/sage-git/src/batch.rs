use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

use sage_core::error::{AppError, AppResult};
use sage_domain::{
    file_operations::GitFileMutationAction, repository::FileChange, resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::{
    GitProcessPolicy, budget,
    mutation::{is_submodule, mutation_paths, validate_resource_identity},
    parse::ParsedStatus,
};

pub const MAX_BATCH_PATHS: usize = 300;
const WHOLE_FOLDER: &str = ".";

fn is_out_of_reach(workspace: &Workspace, resource: &ResourceRef) -> bool {
    if resource.relative_path.contains('\\') {
        return true;
    }
    let folders = Path::new(&resource.relative_path).ancestors().skip(1);
    folders
        .map(|folder| workspace.root().join(folder))
        .take_while(|folder| folder != workspace.root())
        .any(|folder| folder.symlink_metadata().is_ok_and(|m| m.is_symlink()))
}

/// Validate the complete selection before issuing one contained Git mutation.
/// The caller owns the Project transition lock and the final status refresh.
pub async fn mutate_paths(
    workspace: &Workspace,
    resources: &[ResourceRef],
    action: GitFileMutationAction,
) -> AppResult<usize> {
    if resources.is_empty() || resources.len() > MAX_BATCH_PATHS {
        return Err(AppError::InvalidRequest(
            "Git batch requires 1 to 300 paths".into(),
        ));
    }
    if !matches!(
        action,
        GitFileMutationAction::Stage
            | GitFileMutationAction::Unstage
            | GitFileMutationAction::Discard
    ) {
        return Err(AppError::InvalidRequest(
            "Git batch supports only stage, unstage and discard".into(),
        ));
    }
    let projected = crate::status::status_without_index_refresh(workspace).await?;
    if projected.state != "repository" {
        return Err(AppError::InvalidRequest(
            "Git mutations require a Project root that equals the repository top level".into(),
        ));
    }
    let is_listed = |file: &ResourceRef| projected.changes.iter().any(|c| c.resource == *file);
    let changes = if projected.changes_overflowed && !resources.iter().all(is_listed) {
        crate::status::all_changes(workspace).await?.changes
    } else {
        projected.changes
    };
    mutate_listed(
        workspace,
        resources.iter().collect(),
        &changes,
        action,
        false,
    )
    .await
}

/// Stages or unstages every change, however many there are. Conflicts stay as they are.
pub async fn mutate_all(workspace: &Workspace, action: GitFileMutationAction) -> AppResult<usize> {
    let status = crate::status::all_changes(workspace).await?;
    mutate_all_listed(workspace, &status, action).await
}

/// Refuses when something is staged that the capped list may not have shown: the commit would take
/// more than the person was told.
pub async fn stage_all_to_commit(workspace: &Workspace) -> AppResult<usize> {
    let status = crate::status::all_changes(workspace).await?;
    if status
        .changes
        .iter()
        .any(|change| change.index_status != "unchanged")
    {
        return Err(AppError::InvalidRequest(
            "Some files are already staged or in conflict, but there are too many changes to show \
             them. Stage all changes first, then commit again."
                .into(),
        ));
    }
    mutate_all_listed(workspace, &status, GitFileMutationAction::Stage).await
}

async fn mutate_all_listed(
    workspace: &Workspace,
    status: &ParsedStatus,
    action: GitFileMutationAction,
) -> AppResult<usize> {
    let changes = &status.changes;
    let status_of: fn(&FileChange) -> &str = match action {
        GitFileMutationAction::Stage => |change| &change.worktree_status,
        GitFileMutationAction::Unstage => |change| &change.index_status,
        _ => {
            return Err(AppError::InvalidRequest(
                "all changes can only be staged or unstaged at once".into(),
            ));
        }
    };
    let is_wanted = |change: &&FileChange| !matches!(status_of(change), "unchanged" | "conflicted");
    let wanted = changes.iter().filter(is_wanted);
    let resources = wanted.map(|change| &change.resource).collect();
    let is_everything = status.names_all && !changes.iter().any(crate::parse::is_conflicted);
    mutate_listed(workspace, resources, changes, action, is_everything).await
}

async fn mutate_listed(
    workspace: &Workspace,
    resources: Vec<&ResourceRef>,
    changes: &[FileChange],
    action: GitFileMutationAction,
    is_everything: bool,
) -> AppResult<usize> {
    let submodules: HashSet<_> = changes
        .iter()
        .filter(|change| {
            action == GitFileMutationAction::Discard && is_submodule(workspace, change)
        })
        .map(|change| &change.resource)
        .collect();
    let (mut left_out, mut resources): (HashSet<_>, HashSet<_>) = resources
        .into_iter()
        .partition(|file| submodules.contains(file) || is_out_of_reach(workspace, file));
    let is_everything = is_everything && left_out.is_empty();
    if resources.is_empty() {
        std::mem::swap(&mut left_out, &mut resources);
    }
    for resource in &resources {
        validate_resource_identity(workspace, resource)?;
    }
    let mut paths = BTreeSet::new();
    for change in changes {
        if resources.contains(&change.resource) {
            paths.extend(mutation_paths(workspace, change, action)?);
        }
    }
    if paths.is_empty() {
        return Ok(left_out.len());
    }
    if action == GitFileMutationAction::Stage {
        crate::filters::refuse_filtered_files(workspace, &paths).await?;
    }
    let time_limit = if paths.len() > MAX_BATCH_PATHS {
        budget::UNTIL_DONE
    } else {
        budget::mutation(action)
    };
    let mut arguments = match action {
        GitFileMutationAction::Stage => vec!["add"],
        // Path-limited reset also handles an unborn HEAD, without a separate probe.
        // The caller's final status refresh owns the worktree walk.
        GitFileMutationAction::Unstage => vec!["reset", "--quiet", "--no-refresh"],
        GitFileMutationAction::Discard => vec!["restore", "--worktree"],
        _ => unreachable!("batch action was validated"),
    };
    arguments.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    if is_everything {
        paths = BTreeSet::from([WHOLE_FOLDER.to_owned()]);
    }
    // The contained runner supplies --literal-pathspecs. Keep the bounded paths
    // off the command line, which has a 32,767-character limit on Windows.
    let input = paths.into_iter().fold(Vec::new(), |mut input, path| {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
        input
    });
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &arguments,
        64 * 1024,
        GitProcessPolicy::mutation(time_limit).with_stdin(input),
    )
    .await?;
    crate::ensure_success(&output).map(|()| left_out.len())
}
