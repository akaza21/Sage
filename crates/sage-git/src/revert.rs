use sage_core::error::AppResult;

use crate::{
    budget,
    sequence_continue::{Sequence, continue_sequence},
};
use sage_workspace::Workspace;

pub async fn continue_revert(workspace: &Workspace) -> AppResult<()> {
    continue_revert_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(budget::MUTATION),
    )
    .await
}

pub(crate) async fn continue_revert_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    continue_sequence(workspace, Sequence::Revert, process_policy).await
}

#[cfg(test)]
mod tests {
    use std::fs;

    use uuid::Uuid;

    use super::*;
    use sage_domain::{
        file_operations::GitFileMutationAction, repository::FileChange, resource::ResourceRef,
    };
    use sage_workspace::Workspace;

    use crate::{conflict, test_fixture::git};

    fn conflicted(path: &str) -> FileChange {
        FileChange {
            resource: ResourceRef {
                root_id: "root-a".into(),
                relative_path: path.into(),
            },
            original_resource: None,
            index_status: "conflicted".into(),
            worktree_status: "conflicted".into(),
            additions: None,
            deletions: None,
            blob_hash: None,
        }
    }

    fn revert_conflict_fixture() -> (std::path::PathBuf, Workspace, ResourceRef) {
        let root = std::env::temp_dir().join(format!("sage-git-revert-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        fs::write(root.join("conflict.txt"), "base\n").unwrap();
        git(&root, &["add", "--", "conflict.txt"]);
        git(&root, &["commit", "-q", "-m", "base"]);
        fs::write(root.join("conflict.txt"), "reverted\n").unwrap();
        fs::write(root.join("extra.txt"), "extra\n").unwrap();
        git(&root, &["add", "--", "conflict.txt", "extra.txt"]);
        git(&root, &["commit", "-q", "-m", "to-revert"]);
        fs::write(root.join("conflict.txt"), "ours\n").unwrap();
        git(&root, &["commit", "-q", "-am", "later"]);
        let revert = crate::process::fixture_git()
            .arg("-C")
            .arg(&root)
            .args(["revert", "--no-edit", "HEAD~1"])
            .output()
            .unwrap();
        assert!(!revert.status.success(), "expected a revert conflict");
        let workspace = Workspace::open("project-a", "root-a", &root).unwrap();
        let resource = workspace.resource("conflict.txt").unwrap();
        (root, workspace, resource)
    }

    #[test]
    fn revert_in_progress_is_true_only_for_revert_head() {
        let (root, workspace, _) = revert_conflict_fixture();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert!(
            runtime
                .block_on(conflict::revert_in_progress(&workspace))
                .unwrap()
        );
        assert!(
            !runtime
                .block_on(conflict::merge_in_progress(&workspace))
                .unwrap()
        );
        assert!(
            !runtime
                .block_on(conflict::rebase_in_progress(&workspace))
                .unwrap()
        );
        assert!(
            !runtime
                .block_on(conflict::cherry_pick_in_progress(&workspace))
                .unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keep_ours_resolves_a_revert_conflict_to_the_current_commit() {
        let (root, workspace, resource) = revert_conflict_fixture();
        let change = conflicted("conflict.txt");
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(conflict::resolve_conflicted_file(
                &workspace,
                &resource,
                &change,
                GitFileMutationAction::KeepOurs,
                crate::GitProcessPolicy::mutation(sage_test_support::test_wait::BUDGET),
            ))
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("conflict.txt")).unwrap(),
            "ours\n"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn continue_revert_completes_after_keep_ours() {
        let (root, workspace, resource) = revert_conflict_fixture();
        let change = conflicted("conflict.txt");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(conflict::resolve_conflicted_file(
                &workspace,
                &resource,
                &change,
                GitFileMutationAction::KeepOurs,
                crate::GitProcessPolicy::mutation(sage_test_support::test_wait::BUDGET),
            ))
            .unwrap();
        runtime.block_on(continue_revert(&workspace)).unwrap();
        assert!(
            !runtime
                .block_on(conflict::revert_in_progress(&workspace))
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(root.join("conflict.txt")).unwrap(),
            "ours\n"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn continue_revert_rejects_unmerged_paths_and_idle_repositories() {
        let (root, workspace, _) = revert_conflict_fixture();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let unmerged = runtime.block_on(continue_revert(&workspace)).unwrap_err();
        assert!(unmerged.to_string().contains("resolved conflicts"));
        fs::remove_dir_all(root).unwrap();

        let idle = std::env::temp_dir().join(format!("sage-git-norevert-{}", Uuid::new_v4()));
        fs::create_dir_all(&idle).unwrap();
        git(&idle, &["init", "-q"]);
        git(&idle, &["config", "user.email", "sage@example.invalid"]);
        git(&idle, &["config", "user.name", "Sage Test"]);
        fs::write(idle.join("ok.txt"), "ok\n").unwrap();
        git(&idle, &["add", "--", "ok.txt"]);
        git(&idle, &["commit", "-q", "-m", "ok"]);
        let idle_workspace = Workspace::open("project-a", "root-a", &idle).unwrap();
        let idle_error = runtime
            .block_on(continue_revert(&idle_workspace))
            .unwrap_err();
        assert!(idle_error.to_string().contains("in-progress revert"));
        fs::remove_dir_all(idle).unwrap();
    }
}
