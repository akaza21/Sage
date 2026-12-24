//! Editor Source Control contracts on real Git repositories:
//! 1. `project_status` spends one `MAX_STATUS_CHANGES` (300) budget across every root of a
//!    project; a root the budget cuts reports `truncated` + `changes_overflowed`.
//! 2. Stage -> unstage -> discard -> commit moves an edit through index, worktree, and HEAD.

use std::fs;

use sage_domain::file_operations::GitFileMutationAction::{Discard, Stage, Unstage};
use sage_domain::resource::ResourceRef;
use sage_git::last_commit::{amend_last_commit, undo_last_commit};
use sage_git::public_error::{pull, remote_transport};
use sage_git::pull::pull_fast_forward;
use sage_git::remote_transport::{push_listed_remote, sync_listed_remote};
use sage_git::{
    MAX_STATUS_CHANGES, batch::mutate_paths, commit::commit_staged, mutation::mutate_file,
};
use sage_test_support::{
    factories::{TestFolders, fixture_git_stdout, init_fixture_git_repo, run_fixture_git},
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
fn a_file_that_cannot_be_read_leaves_the_other_changes_and_their_counts() {
    let dir = TempDir::new("sage-git-held");
    let root = dir.path();
    init_fixture_git_repo(root);
    let held = root.join("held.txt");
    let write = |text: &str| {
        for path in [&held, &root.join("free.txt")] {
            fs::write(path, text).unwrap();
        }
    };
    write("one\n");
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "seed"]);
    write("one\ntwo\n");
    #[cfg(windows)]
    let _holder = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut alone = fs::OpenOptions::new();
        alone.read(true).share_mode(0).open(&held).unwrap()
    };
    #[cfg(unix)]
    {
        fs::remove_file(&held).unwrap();
        let mut fifo = std::process::Command::new("mkfifo");
        assert!(fifo.arg(&held).status().unwrap().success());
    }

    let ws = Workspace::open("proj-held", "root-held", root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let status = runtime.block_on(sage_git::status(&ws)).unwrap();
    let mut listed = status.changes.iter();
    let mut next = || {
        listed
            .next()
            .map(|c| (&*c.resource.relative_path, c.additions))
    };
    assert_eq!(next(), Some(("free.txt", Some(1))));
    assert_eq!(next(), Some(("held.txt", None)));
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

#[test]
fn files_that_are_no_longer_changed_do_not_stop_the_others() {
    let folder = TempDir::new("sage-git-older-list");
    let root = folder.path();
    init_fixture_git_repo(root);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    fs::write(root.join("put back.txt"), "one\n").unwrap();
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "seed"]);
    fs::write(root.join("a.txt"), "two\n").unwrap();
    let workspace = Workspace::open("p", "r", root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let [changed, put_back] = ["a.txt", "put back.txt"].map(|path| ResourceRef {
        root_id: "r".into(),
        relative_path: path.into(),
    });
    let shown = [changed, put_back.clone()];
    let change = |files: &[ResourceRef], action| {
        runtime
            .block_on(mutate_paths(&workspace, files, action))
            .unwrap();
        fixture_git_stdout(root, &["status", "--porcelain"])
    };
    assert_eq!(change(&shown, Stage), "M  a.txt\n");
    assert_eq!(change(&shown, Stage), "M  a.txt\n");
    for action in [Stage, Unstage, Discard] {
        let only_put_back = change(std::slice::from_ref(&put_back), action);
        assert_eq!(only_put_back, "M  a.txt\n", "{action:?}");
        runtime
            .block_on(mutate_file(&workspace, &put_back, action))
            .unwrap();
    }
    assert_eq!(change(&shown, Unstage), " M a.txt\n");
    assert_eq!(change(&shown, Discard), "");

    run_fixture_git(root, &["rm", "-q", "--cached", "put back.txt"]);
    runtime
        .block_on(mutate_file(&workspace, &put_back, Stage))
        .unwrap();
    let left = fixture_git_stdout(root, &["status", "--porcelain"]);
    assert_eq!(left, "", "removed from Git, still in the folder");
}

#[test]
fn the_last_commit_is_amended_or_undone_only_until_it_is_pushed() {
    let folders = TestFolders::new("sage-git-last-commit");
    let (remote, root) = (folders.root("remote.git"), folders.root("work"));
    run_fixture_git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    init_fixture_git_repo(&root);
    let git = |args: &[&str]| fixture_git_stdout(&root, args).trim().to_owned();
    let write = |name: &str| {
        fs::write(root.join(name), "x\n").unwrap();
        git(&["add", name]);
    };
    write("a.txt");
    git(&["commit", "-q", "-m", "seed"]);
    git(&["remote", "add", "origin", &remote.to_string_lossy()]);
    let ws = Workspace::open("p", "r", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let head = || git(&["rev-parse", "HEAD"]);
    let amend = |sha: &str, message| runtime.block_on(amend_last_commit(&ws, sha, message));
    let undo = |sha: &str| runtime.block_on(undo_last_commit(&ws, sha));
    let sync = || runtime.block_on(sync_listed_remote(&ws, "origin"));
    sync().unwrap();
    let pushed = head();
    assert!(amend(&pushed, Some("other")).is_err() && undo(&pushed).is_err());

    write("b.txt");
    git(&[
        "commit",
        "-q",
        "-m",
        "add b",
        "--author=Mira <mira@example.invalid>",
    ]);
    write("c.txt");
    let shown = head();
    amend(&shown, None).unwrap();
    assert_eq!(git(&["log", "-1", "--format=%s %an"]), "add b Mira");
    assert!(amend(&shown, None).is_err() && undo(&shown).is_err());
    amend(&head(), Some("add both\n\n# kept")).unwrap();
    assert_eq!(undo(&head()).unwrap(), "add both\n\n# kept");
    assert_eq!(head(), pushed);
    assert_eq!(git(&["diff", "--cached", "--name-only"]), "b.txt\nc.txt");

    git(&["commit", "-q", "-m", "add both"]);
    let ahead = head();
    sync().unwrap();
    assert_eq!(git(&["rev-parse", "origin/main"]), ahead);
    git(&["reset", "-q", "--hard", &pushed]);
    sync().unwrap();
    assert_eq!(head(), ahead);
    git(&["reset", "-q", "--hard", &pushed]);
    write("d.txt");
    git(&["commit", "-q", "-m", "other"]);
    git(&["update-ref", "refs/remotes/origin/main", &pushed]);
    let push = push_listed_remote(&ws, "origin");
    let error = remote_transport(&runtime.block_on(push).unwrap_err());
    assert!(error.contains("commits that you don't have"), "{error}");
    let pulled = pull(&runtime.block_on(pull_fast_forward(&ws)).unwrap_err());
    for error in [pulled, sync().unwrap_err().to_string()] {
        assert!(error.contains("both have new commits"), "{error}");
    }
}
