//! Editor Source Control contracts on real Git repositories:
//! 1. `project_status` spends one `MAX_STATUS_CHANGES` (300) budget across every root of a
//!    project; a root the budget cuts reports `truncated` + `changes_overflowed`.
//! 2. Stage -> unstage -> discard -> commit moves an edit through index, worktree, and HEAD.

use std::fs;

use sage_domain::file_operations::GitFileMutationAction::{Discard, Stage, Unstage};
use sage_domain::resource::ResourceRef;
use sage_git::{MAX_STATUS_CHANGES, commit::commit_staged, mutation::mutate_file};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

#[test]
fn project_status_shares_one_change_budget_across_roots() {
    let roots = [
        TempDir::new("sage-git-cap-a"),
        TempDir::new("sage-git-cap-b"),
    ];
    for dir in &roots {
        init_fixture_git_repo(dir.path());
        for i in 0..200 {
            fs::write(dir.path().join(format!("u{i:03}.txt")), "x\n").expect("write");
        }
    }
    let pairs = ["root-a", "root-b"]
        .iter()
        .zip(&roots)
        .map(|(id, dir)| {
            let ws = Workspace::open("proj-cap", id, dir.path()).map_err(|e| e.to_string());
            ((*id).to_owned(), ws)
        })
        .collect();
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let status = runtime.block_on(sage_git::project_status(pairs));

    let listed: Vec<usize> = status.roots.iter().map(|r| r.changes.len()).collect();
    assert_eq!(listed, [200, MAX_STATUS_CHANGES - 200]);
    assert!(!status.roots[0].truncated && !status.roots[0].changes_overflowed);
    assert!(status.roots[1].truncated && status.roots[1].changes_overflowed);
    assert!(
        status.truncated,
        "project must report the cut so the UI shows its cap notice"
    );
}

#[test]
fn stage_unstage_discard_and_commit_round_trip() {
    let dir = TempDir::new("sage-git-lifecycle");
    let root = dir.path();
    init_fixture_git_repo(root);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "seed"]);
    let ws = Workspace::open("proj-life", "root-life", root).expect("open workspace");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = ResourceRef {
        root_id: "root-life".into(),
        relative_path: "a.txt".into(),
    };
    let statuses = || {
        let st = runtime.block_on(sage_git::status(&ws)).expect("status");
        let rows = st.changes.into_iter();
        rows.map(|c| (c.index_status, c.worktree_status))
            .collect::<Vec<_>>()
    };
    let row = |index: &str, worktree: &str| (index.to_owned(), worktree.to_owned());

    fs::write(root.join("a.txt"), "two\n").unwrap();
    for (action, expected) in [
        (Stage, vec![row("modified", "unchanged")]),
        (Unstage, vec![row("unchanged", "modified")]),
        (Discard, vec![]),
    ] {
        runtime.block_on(mutate_file(&ws, &res, action)).unwrap();
        assert_eq!(statuses(), expected, "after {action:?}");
    }
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one\n");
    fs::write(root.join("a.txt"), "three\n").unwrap();
    runtime.block_on(mutate_file(&ws, &res, Stage)).unwrap();
    runtime.block_on(commit_staged(&ws, "Update a")).unwrap();
    assert!(statuses().is_empty(), "the commit holds the staged edit");
}
