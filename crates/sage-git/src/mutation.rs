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
    if changes.peek().is_none() && (projected.truncated || projected.changes_overflowed) {
        return Err(AppError::InvalidRequest(
            "there are too many changes to find this file among them".into(),
        ));
    }
    let paths = changes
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

/// Empty when the file already is as `action` would leave it, because the list that a person sees
/// can be older than the folder.
pub(crate) fn mutation_paths(
    workspace: &Workspace,
    change: &FileChange,
    action: GitFileMutationAction,
) -> AppResult<Vec<String>> {
    if change.index_status == "conflicted" || change.worktree_status == "conflicted" {
        return Err(AppError::InvalidRequest(
            "conflicted files require the later conflict workflow".into(),
        ));
    }
    let mut paths = vec![change.resource.relative_path.clone()];
    if let Some(original) = &change.original_resource {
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
            return Err(AppError::InvalidRequest(
                "conflicted files require the later conflict workflow".into(),
            ));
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
            return Err(AppError::InvalidRequest(
                "conflicted files require the later conflict workflow".into(),
            ));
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
    let canonical = workspace.git_resource_identity(resource)?;
    if canonical != *resource {
        return Err(AppError::InvalidRequest(
            "Git mutation requires the canonical root-qualified resource identity".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_fixture::git;

    #[test]
    fn stage_unstage_discard_and_reject_invalid_resources() {
        let base = sage_test_support::temp_dir::TestTempDir::new("sage-git-mutation");
        let root = base.join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("tracked.txt"), "base\n").unwrap();
        git(&root, &["add", "--", "tracked.txt"]);
        git(&root, &["commit", "-q", "-m", "init"]);

        let workspace = Workspace::open("project-a", "root-a", &root).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let tracked = workspace.resource("tracked.txt").unwrap();

        fs::write(root.join("tracked.txt"), "edited\n").unwrap();
        rt.block_on(mutate_file(
            &workspace,
            &tracked,
            GitFileMutationAction::Stage,
        ))
        .unwrap();
        let s = rt.block_on(crate::status(&workspace)).unwrap();
        assert_eq!(s.changes[0].index_status, "modified");
        assert_eq!(s.changes[0].worktree_status, "unchanged");

        rt.block_on(mutate_file(
            &workspace,
            &tracked,
            GitFileMutationAction::Unstage,
        ))
        .unwrap();
        let s = rt.block_on(crate::status(&workspace)).unwrap();
        assert_eq!(s.changes[0].index_status, "unchanged");
        assert_eq!(s.changes[0].worktree_status, "modified");

        rt.block_on(mutate_file(
            &workspace,
            &tracked,
            GitFileMutationAction::Discard,
        ))
        .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "base\n"
        );
        assert!(
            rt.block_on(crate::status(&workspace))
                .unwrap()
                .changes
                .is_empty()
        );

        let escape = ResourceRef {
            root_id: "root-a".into(),
            relative_path: "../outside.txt".into(),
        };
        assert!(matches!(
            rt.block_on(mutate_file(
                &workspace,
                &escape,
                GitFileMutationAction::Stage
            )),
            Err(AppError::InvalidRequest(_))
        ));
    }
}
