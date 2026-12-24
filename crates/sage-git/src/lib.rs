pub mod batch;
mod block_patch;
mod block_undo;
pub mod blocks;
pub mod branch_create;
pub mod branch_diff;
mod branch_diff_parse;
mod branches;
pub mod budget;
pub mod change_stamp;
pub mod checkout;
mod cli;
pub mod clone;
pub mod command_log;
pub mod commit;
pub mod commit_graph;
#[cfg(test)]
mod config_refusal_tests;
pub mod conflict;
pub mod diff;
mod diff_parse;
pub mod discovery;
pub mod file_history;
mod filters;
pub mod gh_program;
mod history;
mod identity;
mod in_progress;
pub mod last_commit;
#[cfg(test)]
mod leftover_lock_tests;
pub mod merge_commit;
pub mod mutation;
mod oid;
mod parse;
pub mod process;
pub mod public_error;
pub mod pull;
pub mod remote_transport;
mod remotes;
pub mod revert;
pub mod sequence_abort;
mod sequence_continue;
pub mod stash;
mod status;
mod status_cache;
pub mod summary;
#[cfg(any(test, feature = "test-support"))]
pub mod test_fixture;
mod workspace;
pub mod worktrees;

pub use crate::branch_diff::{
    BranchDiffGap, BranchDiffResolution, BranchDiffTarget, MAX_BRANCH_DIFF_FILES_PER_ROOT,
    MAX_BRANCH_DIFF_ROOTS, MultiRepoBranchDiff, RootBranchDiff, multi_repo_branch_diff,
    root_branch_diff,
};
pub use crate::branches::{
    BranchDetail, LocalBranchList, delete_merged_branch, list_branches_by_last_commit,
    list_local_branches,
};
#[cfg(feature = "test-support")]
pub use crate::cli::run_git_with_policy;
pub(crate) use crate::cli::{
    GitOutput, GitProcessPolicy, ensure_success, repository_boundary_from_output,
    run_git_with_authority,
};
pub use crate::cli::{RepositoryBoundary, repository_boundary, run_git};
pub(crate) use crate::diff::repository_diff_base;
pub use crate::parse::MAX_CHANGES as MAX_STATUS_CHANGES;
pub use crate::status::{project_status, status};
pub use crate::status_cache::{CachedStatusBaseline, cached_status_baseline};

#[cfg(test)]
mod tests {
    use std::fs;
    use uuid::Uuid;

    use super::*;
    use crate::diff::file_diff;
    use crate::test_fixture::git;
    use sage_workspace::Workspace;

    #[test]
    fn reads_status_and_diff_from_the_git_cli() {
        let root = std::env::temp_dir().join(format!("sage-git-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("src")).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("src/main.rs"), "fn old() {}\n").unwrap();
        git(&root, &["add", "src/main.rs"]);
        git(&root, &["commit", "-q", "-m", "fixture"]);
        fs::write(root.join("src/main.rs"), "fn new() {}\n").unwrap();

        let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let status = runtime.block_on(status(&workspace)).unwrap();
        let diff = runtime
            .block_on(file_diff(
                &workspace,
                &workspace.resource("src/main.rs").unwrap(),
            ))
            .unwrap();

        assert_eq!(status.changes.len(), 1);
        assert_eq!(status.changes[0].resource.relative_path, "src/main.rs");
        assert_eq!(status.changes[0].additions, Some(1));
        assert_eq!(status.changes[0].deletions, Some(1));
        assert_eq!(diff.hunks.len(), 1);
        assert_eq!(diff.hunks[0].lines[0].kind, "removed");
        assert_eq!(diff.hunks[0].lines[1].kind, "added");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn diff_view_reports_repository_textconv_refusal_without_running_the_driver() {
        let root = std::env::temp_dir().join(format!("sage-git-textconv-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        fs::write(root.join(".gitattributes"), "*.txt diff=sentinel\n").unwrap();
        fs::write(root.join("notes.txt"), "old\n").unwrap();
        git(&root, &["add", "--", ".gitattributes", "notes.txt"]);
        git(&root, &["commit", "-q", "-m", "fixture"]);
        fs::write(root.join("notes.txt"), "new\n").unwrap();
        let sentinel = root.join("textconv-ran");
        git(
            &root,
            &[
                "config",
                "diff.sentinel.textconv",
                "echo ran > textconv-ran; cat",
            ],
        );

        let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime
            .block_on(file_diff(
                &workspace,
                &workspace.resource("notes.txt").unwrap(),
            ))
            .unwrap_err();
        assert!(matches!(
            error,
            sage_core::error::AppError::UnsafeRepositoryConfig(_)
        ));
        assert!(error.to_string().contains("diff.sentinel.textconv"));
        assert!(!sentinel.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
