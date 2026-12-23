use std::{fs, path::Path};

use sage_core::error::AppError;
use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
use sage_git::{batch::mutate_paths, commit::commit_staged, mutation::mutate_file};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

const POINTER: &str = "version https://git-lfs.github.com/spec/v1\noid sha256:4d7a\nsize 12345\n";

fn repository(attributes: &str) -> (TestTempDir, Workspace) {
    let dir = TestTempDir::new("sage-git-filters");
    init_fixture_git_repo(dir.path());
    fs::write(dir.path().join(".gitattributes"), attributes).unwrap();
    fs::write(dir.path().join("a b.bin"), POINTER).unwrap();
    fs::write(dir.path().join("plain.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "seed"]);
    let workspace = Workspace::open("project", "root", dir.path()).unwrap();
    (dir, workspace)
}

fn resource(path: &str) -> ResourceRef {
    ResourceRef {
        root_id: "root".into(),
        relative_path: path.into(),
    }
}

fn staged(root: &Path) -> bool {
    !std::process::Command::new("git")
        .args(["diff", "--cached", "--quiet"])
        .current_dir(root)
        .status()
        .unwrap()
        .success()
}

fn message<T: std::fmt::Debug>(result: Result<T, AppError>) -> String {
    match result {
        Err(AppError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_whole_lfs_file_is_not_staged() {
    let (dir, workspace) = repository("*.bin filter=lfs\n");
    let root = dir.path();
    fs::write(root.join("a b.bin"), "whole content").unwrap();
    fs::write(root.join("plain.txt"), "two\n").unwrap();
    fs::write(root.join("new.bin"), "whole content").unwrap();

    let stage = GitFileMutationAction::Stage;
    for path in ["a b.bin", "new.bin"] {
        let refused = message(mutate_file(&workspace, &resource(path), stage).await);
        assert!(refused.contains(path) && refused.contains("lfs"));
    }
    let both = [resource("plain.txt"), resource("a b.bin")];
    let refused = message(mutate_paths(&workspace, &both, stage).await);
    assert!(refused.contains("a b.bin") && refused.contains("Git itself"));
    assert!(!staged(root));

    fs::write(root.join("new.bin"), POINTER).unwrap();
    fs::remove_file(root.join("a b.bin")).unwrap();
    for path in ["plain.txt", "new.bin", "a b.bin"] {
        mutate_file(&workspace, &resource(path), stage)
            .await
            .unwrap();
    }
    commit_staged(&workspace, "plain, pointer and deleted")
        .await
        .unwrap();
}

#[tokio::test]
async fn a_filter_nobody_set_up_does_not_stop_staging() {
    for attributes in [
        "*.bin filter=sage-test-undefined\n",
        "*.bin filter=lfs\n*.bin -filter\n",
        "*.bin filter\n",
    ] {
        let (dir, workspace) = repository(attributes);
        fs::write(dir.path().join("a b.bin"), "changed\n").unwrap();
        mutate_file(
            &workspace,
            &resource("a b.bin"),
            GitFileMutationAction::Stage,
        )
        .await
        .unwrap();
        commit_staged(&workspace, "changed").await.unwrap();
    }
}

#[tokio::test]
async fn a_staged_whole_file_is_not_committed_where_a_pointer_belongs() {
    let (dir, workspace) = repository("*.bin filter=lfs\n");
    let root = dir.path();
    for whole in ["small".to_owned(), "large".repeat(1000)] {
        fs::write(root.join("a b.bin"), &whole).unwrap();
        fs::write(root.join("z.bin"), POINTER).unwrap();
        git(root, &["add", "."]);
        let refused = message(commit_staged(&workspace, "whole").await);
        assert!(refused.contains("a b.bin") && refused.contains("pointer"));
    }
    fs::write(root.join("a b.bin"), POINTER.replace("4d7a", "99ff")).unwrap();
    fs::write(root.join("empty.bin"), "").unwrap();
    git(root, &["add", "."]);
    commit_staged(&workspace, "pointers").await.unwrap();
    assert!(!staged(root));
}
