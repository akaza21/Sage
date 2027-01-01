//! Black-box contracts for temporary-index Git workspace checkpoints (`sage-git::checkpoints`).
//!
//! Contracts locked in:
//! 1. Capturing checkpoints via temporary `GIT_INDEX_FILE` leaves `.git/index`, `HEAD`,
//!    `git status --porcelain`, and `git stash list` untouched, and enforces the 100-ref FIFO cap.
//! 2. `diff_trees` and `restore_checkpoint_tree` detect added/modified/deleted files, fail closed
//!    above `max_files`, restore working-tree files cleanly without mutating `.git/index`, and
//!    skip non-Git folders and in-progress merges.

use std::fs;

use sage_git::checkpoints::{
    CHECKPOINT_REF_PREFIX, CheckpointFileStatus, MAX_CHECKPOINT_REFS, capture_checkpoint,
    diff_trees, restore_checkpoint_tree, snapshot_working_tree_oid,
};
use sage_test_support::{
    factories::{fixture_git_stdout as git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

#[tokio::test]
async fn checkpoint_capture_isolates_user_index_and_prunes_past_100_refs() {
    let dir = TestTempDir::new("sage-cp-cap");
    let root = dir.path();
    init_fixture_git_repo(root);
    fs::write(root.join("a.rs"), "fn v1() {}\n").unwrap();
    git(root, &["add", "a.rs"]);
    git(root, &["commit", "-q", "-m", "init"]);

    // Leave user staged change + untracked file untouched across all checkpoints.
    fs::write(root.join("a.rs"), "fn staged_by_user() {}\n").unwrap();
    git(root, &["add", "a.rs"]);
    fs::write(root.join("notes.txt"), "untracked\n").unwrap();

    let index_before = fs::read(root.join(".git/index")).unwrap();
    let head_before = git_stdout(root, &["rev-parse", "HEAD"]).trim().to_owned();
    let status_before = git_stdout(root, &["status", "--porcelain"]);
    let stash_before = git_stdout(root, &["stash", "list"]);

    let workspace = Workspace::open("proj-1", "root-1", root).unwrap();
    let first = capture_checkpoint(&workspace, "cp-0000")
        .await
        .unwrap()
        .expect("checkpoint captured");
    assert_eq!(first.checkpoint_ref, "refs/sage/checkpoints/cp-0000");
    assert_eq!(first.head_oid.as_deref(), Some(head_before.as_str()));
    assert!(first.pruned_refs.is_empty());

    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);
    assert_eq!(git_stdout(root, &["rev-parse", "HEAD"]).trim(), head_before);
    assert_eq!(git_stdout(root, &["status", "--porcelain"]), status_before);
    assert_eq!(git_stdout(root, &["stash", "list"]), stash_before);

    let mut total_pruned = Vec::new();
    for i in 1..(MAX_CHECKPOINT_REFS + 5) {
        let cp = capture_checkpoint(&workspace, &format!("cp-{i:04}"))
            .await
            .unwrap()
            .expect("checkpoint captured");
        total_pruned.extend(cp.pruned_refs);
    }
    assert_eq!(total_pruned.len(), 5);
    let listed = git_stdout(
        root,
        &["for-each-ref", "--format=%(refname)", CHECKPOINT_REF_PREFIX],
    );
    let refs: Vec<&str> = listed.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(refs.len(), MAX_CHECKPOINT_REFS);
    assert!(!refs.contains(&"refs/sage/checkpoints/cp-0000"));
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);
}

#[tokio::test]
async fn checkpoint_diff_and_restore_revert_edits_deletions_and_new_files_preserving_index() {
    let dir = TestTempDir::new("sage-cp-restore");
    let root = dir.path();
    init_fixture_git_repo(root);
    fs::write(root.join("a.rs"), "v1\n").unwrap();
    fs::write(root.join("keep.rs"), "keep\n").unwrap();
    fs::write(root.join("staged.rs"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);

    // User stages a change in .git/index before the agent turn begins.
    fs::write(root.join("staged.rs"), "user-staged\n").unwrap();
    git(root, &["add", "staged.rs"]);
    let index_before = fs::read(root.join(".git/index")).unwrap();

    let workspace = Workspace::open("proj-1", "root-1", root).unwrap();
    let pre = capture_checkpoint(&workspace, "turn-1")
        .await
        .unwrap()
        .expect("pre-turn checkpoint");

    // Agent edits a.rs, deletes keep.rs, and adds nested/new.rs.
    fs::write(root.join("a.rs"), "agent-edit\n").unwrap();
    fs::remove_file(root.join("keep.rs")).unwrap();
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("nested/new.rs"), "created\n").unwrap();

    let cur = snapshot_working_tree_oid(&workspace)
        .await
        .unwrap()
        .expect("current tree oid");
    assert_eq!(
        diff_trees(&workspace, &pre.tree_oid, &cur, 1)
            .await
            .unwrap(),
        None
    );

    let entries = diff_trees(&workspace, &pre.tree_oid, &cur, 100)
        .await
        .unwrap()
        .expect("diff within cap");
    assert_eq!(entries.len(), 3);
    assert!(
        entries
            .iter()
            .any(|e| e.path == "a.rs" && e.status == CheckpointFileStatus::Modified)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "keep.rs" && e.status == CheckpointFileStatus::Deleted)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "nested/new.rs" && e.status == CheckpointFileStatus::Added)
    );

    let restored = restore_checkpoint_tree(&workspace, &pre.tree_oid, &cur, 100)
        .await
        .unwrap();
    assert_eq!(restored.len(), 3);
    assert_eq!(fs::read_to_string(root.join("a.rs")).unwrap(), "v1\n");
    assert_eq!(fs::read_to_string(root.join("keep.rs")).unwrap(), "keep\n");
    assert!(!root.join("nested/new.rs").exists());
    assert!(!root.join("nested").exists());
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);

    // Non-Git directory and in-progress merge return Ok(None) cleanly.
    let plain_dir = TestTempDir::new("sage-cp-non-git");
    let plain_ws = Workspace::open("proj-2", "root-2", plain_dir.path()).unwrap();
    assert!(
        capture_checkpoint(&plain_ws, "plain-1")
            .await
            .unwrap()
            .is_none()
    );

    fs::write(root.join(".git/MERGE_HEAD"), "0".repeat(40)).unwrap();
    assert!(
        capture_checkpoint(&workspace, "during-merge")
            .await
            .unwrap()
            .is_none()
    );
}
