//! Contracts for depth-1 child repo discovery and untracked line-count fairness:
//! 1. `project_status` discovers bounded depth-1 child repos inside a non-Git parent
//!    (skipping hidden dirs / `node_modules`), rewriting `FileChange.resource` onto
//!    the parent root while preserving nested-repo and broken-`.git` diagnostics.
//! 2. `status` counts small untracked files even when a `>512 KiB` untracked file is present.

use std::fs;

use sage_git::{CHILD_REPOSITORY_STATE, parse_child_root_id, project_status, status};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

#[test]
fn parent_folder_discovers_child_repos_and_keeps_nested_or_broken_messages() {
    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. Parent container folder with two child repos + ignored hidden & node_modules repos.
    let container = TestTempDir::new("sage-child-repos");
    for name in ["alpha", "beta", ".hidden", "node_modules"] {
        let dir = container.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        init_fixture_git_repo(&dir);
        fs::write(dir.join("seed.txt"), "one\ntwo\n").unwrap();
        run_fixture_git(&dir, &["add", "."]);
        run_fixture_git(&dir, &["commit", "-q", "-m", "seed"]);
    }
    let alpha = container.path().join("alpha");
    fs::write(alpha.join("seed.txt"), "one\nchanged\nadded\n").unwrap();
    let beta = container.path().join("beta");
    run_fixture_git(&beta, &["checkout", "-q", "--detach"]);

    let ws = Workspace::open("proj", "r-parent", container.path()).unwrap();
    let res = rt.block_on(project_status(vec![("r-parent".into(), Ok(ws))]));
    assert_eq!(
        res.roots.len(),
        2,
        "only alpha and beta should be discovered"
    );

    let (first, second) = (&res.roots[0], &res.roots[1]);
    assert_eq!(first.state, CHILD_REPOSITORY_STATE);
    assert_eq!(
        parse_child_root_id(&first.root_id),
        Some(("r-parent", "alpha"))
    );
    assert_eq!(first.branch.as_deref(), Some("main"));
    assert_eq!(first.changes.len(), 1);
    assert_eq!(first.changes[0].resource.root_id, "r-parent");
    assert_eq!(first.changes[0].resource.relative_path, "alpha/seed.txt");
    assert_eq!(
        (first.changes[0].additions, first.changes[0].deletions),
        (Some(2), Some(1))
    );

    assert_eq!(second.state, CHILD_REPOSITORY_STATE);
    assert_eq!(
        parse_child_root_id(&second.root_id),
        Some(("r-parent", "beta"))
    );
    assert!(
        second
            .branch
            .as_deref()
            .is_some_and(|b| b.ends_with(" (detached)"))
    );
    assert!(second.changes.is_empty());

    // 2. Subdirectory inside a parent repo and broken `.git` keep diagnostic messages (no child scan).
    let sub = alpha.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let broken = TestTempDir::new("sage-broken-git");
    fs::write(broken.path().join(".git"), "gitdir: /nonexistent/path\n").unwrap();
    for (id, path, needle) in [
        ("r-sub", sub.as_path(), "inside a parent Git repository"),
        ("r-broken", broken.path(), "gitdir"),
    ] {
        let w = Workspace::open("proj", id, path).unwrap();
        let st = rt.block_on(project_status(vec![(id.into(), Ok(w))]));
        assert_eq!(st.roots.len(), 1);
        assert_eq!(st.roots[0].state, "notRepository");
        let msg = st.roots[0].message.as_deref().unwrap_or("");
        assert!(msg.contains(needle), "{id}: {msg}");
    }
}

#[test]
fn large_untracked_file_does_not_starve_small_untracked_line_counts() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = TestTempDir::new("sage-untracked-fair");
    init_fixture_git_repo(dir.path());
    fs::write(dir.path().join("aaa_huge.json"), "x\n".repeat(400_000)).unwrap();
    fs::write(
        dir.path().join("zzz_small.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .unwrap();

    let ws = Workspace::open("proj", "r1", dir.path()).unwrap();
    let st = rt.block_on(status(&ws)).unwrap();
    let find = |p: &str| {
        st.changes
            .iter()
            .find(|c| c.resource.relative_path == p)
            .unwrap()
    };
    assert_eq!(find("zzz_small.rs").additions, Some(3));
    assert_eq!(find("zzz_small.rs").deletions, Some(0));
    assert_eq!(find("aaa_huge.json").additions, None);
}
