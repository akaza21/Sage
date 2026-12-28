use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    time::Duration,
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

fn is_link(workspace: &Workspace, folder: &Path) -> bool {
    let folder = workspace.root().join(folder);
    folder.symlink_metadata().is_ok_and(|m| m.is_symlink())
}

fn folders_of(resource: &ResourceRef) -> impl Iterator<Item = &Path> {
    let folders = Path::new(&resource.relative_path).ancestors().skip(1);
    folders.filter(|folder| !folder.as_os_str().is_empty())
}

fn is_out_of_reach(workspace: &Workspace, resource: &ResourceRef) -> bool {
    resource.relative_path.contains('\\')
        || folders_of(resource).any(|folder| is_link(workspace, folder))
}

fn are_all_in_reach(workspace: &Workspace, resources: &[&ResourceRef]) -> bool {
    let folders: HashSet<_> = resources.iter().flat_map(|file| folders_of(file)).collect();
    !resources
        .iter()
        .any(|file| file.relative_path.contains('\\'))
        && !folders.iter().any(|folder| is_link(workspace, folder))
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
    mutate_listed(workspace, resources.iter().collect(), &changes, action).await
}

/// Stages or unstages every change, however many there are. Conflicts stay as they are.
pub async fn mutate_all(workspace: &Workspace, action: GitFileMutationAction) -> AppResult<usize> {
    let status = crate::status::all_changes_as_git_names_them(workspace).await?;
    mutate_all_listed(workspace, status, action).await
}

/// Refuses when something is staged that the capped list may not have shown: the commit would take
/// more than the person was told.
pub async fn stage_all_to_commit(workspace: &Workspace) -> AppResult<usize> {
    let status = crate::status::all_changes_as_git_names_them(workspace).await?;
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
    mutate_all_listed(workspace, status, GitFileMutationAction::Stage).await
}

async fn mutate_all_listed(
    workspace: &Workspace,
    mut status: ParsedStatus,
    action: GitFileMutationAction,
) -> AppResult<usize> {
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
    let is_unclear =
        |change: &FileChange| status_of(change) == "unknown" || crate::parse::is_conflicted(change);
    if status.names_all && !status.changes.iter().any(is_unclear) {
        let wanted = status.changes.iter().filter(is_wanted);
        let wanted: Vec<_> = wanted.map(|change| &change.resource).collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        if are_all_in_reach(workspace, &wanted) {
            let paths = wanted.iter().map(|file| &file.relative_path);
            refuse_unstageable(workspace, paths, action).await?;
            let limit = time_limit(wanted.len(), action);
            return run(workspace, [WHOLE_FOLDER], action, limit)
                .await
                .map(|()| 0);
        }
    }
    crate::status::name_as_on_disk(workspace, &mut status.changes);
    let wanted = status.changes.iter().filter(is_wanted);
    let resources = wanted.map(|change| &change.resource).collect();
    mutate_listed(workspace, resources, &status.changes, action).await
}

async fn mutate_listed(
    workspace: &Workspace,
    resources: Vec<&ResourceRef>,
    changes: &[FileChange],
    action: GitFileMutationAction,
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
    refuse_unstageable(workspace, &paths, action).await?;
    let limit = time_limit(paths.len(), action);
    let paths = paths.iter().map(String::as_str);
    run(workspace, paths, action, limit)
        .await
        .map(|()| left_out.len())
}

async fn refuse_unstageable<'a>(
    workspace: &Workspace,
    paths: impl IntoIterator<Item = &'a String>,
    action: GitFileMutationAction,
) -> AppResult<()> {
    if action == GitFileMutationAction::Stage {
        crate::filters::refuse_filtered_files(workspace, paths).await?;
    }
    Ok(())
}

fn time_limit(files: usize, action: GitFileMutationAction) -> Duration {
    if files > MAX_BATCH_PATHS {
        budget::UNTIL_DONE
    } else {
        budget::mutation(action)
    }
}

async fn run<'a>(
    workspace: &Workspace,
    paths: impl IntoIterator<Item = &'a str>,
    action: GitFileMutationAction,
    time_limit: Duration,
) -> AppResult<()> {
    let mut arguments = match action {
        GitFileMutationAction::Stage => vec!["add"],
        // Path-limited reset also handles an unborn HEAD, without a separate probe.
        // The caller's final status refresh owns the worktree walk.
        GitFileMutationAction::Unstage => vec!["reset", "--quiet", "--no-refresh"],
        GitFileMutationAction::Discard => vec!["restore", "--worktree"],
        _ => unreachable!("batch action was validated"),
    };
    arguments.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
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
    crate::ensure_success(&output)
}
