//! Contracts for depth-1 child repo discovery and untracked line-count fairness:
//! 1. `project_status` keeps `roots` strictly registered roots, populates bounded (`16`, sorted)
//!    `child_repos` (skipping hidden, `node_modules`, symlinks/junctions), enforces the shared
//!    `300`-change budget across children, and preserves nested/broken `.git` messages.
//! 2. `status` counts untracked files over 512 KiB within 10 MiB and never lets a >10 MiB file
//!    starve small untracked files.

use std::fs;
use std::path::Path;

use sage_git::{
    CHILD_REPOSITORY_STATE, MAX_CHILD_REPOS, parse_child_root_id, project_status, status,
};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

fn seed_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    init_fixture_git_repo(dir);
    fs::write(dir.join("seed.txt"), "one\ntwo\n").unwrap();
    run_fixture_git(dir, &["add", "."]);
    run_fixture_git(dir, &["commit", "-q", "-m", "seed"]);
}

fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn parent_folder_discovers_child_repos_and_keeps_nested_or_broken_messages() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let container = TestTempDir::new("sage-child-repos");
    let external = TestTempDir::new("sage-external-repo");
    seed_repo(external.path());
    for name in ["alpha", "beta", ".hidden", "node_modules"] {
        seed_repo(&container.path().join(name));
    }
    link_dir(&container.path().join("linked"), external.path());
    let (alpha, beta) = (
        container.path().join("alpha"),
        container.path().join("beta"),
    );
    fs::write(alpha.join("seed.txt"), "one\nchanged\nadded\n").unwrap();
    run_fixture_git(&beta, &["checkout", "-q", "--detach"]);

    let ws = Workspace::open("proj", "r-parent", container.path()).unwrap();
    let res = rt.block_on(project_status(vec![("r-parent".into(), Ok(ws))]));
    assert_eq!(
        (
            res.roots.len(),
            res.roots[0].state.as_str(),
            res.roots[0].changes.len()
        ),
        (1, "notRepository", 0)
    );
    assert_eq!(res.child_repos.len(), 2);

    let (first, second) = (&res.child_repos[0], &res.child_repos[1]);
    assert_eq!(
        (
            first.state.as_str(),
            parse_child_root_id(&first.root_id),
            first.branch.as_deref()
        ),
        (
            CHILD_REPOSITORY_STATE,
            Some(("r-parent", "alpha")),
            Some("main")
        )
    );
    assert_eq!(
        (
            first.changes.len(),
            first.changes[0].resource.root_id.as_str(),
            first.changes[0].resource.relative_path.as_str(),
            first.changes[0].additions,
            first.changes[0].deletions
        ),
        (1, "r-parent", "alpha/seed.txt", Some(2), Some(1))
    );
    assert_eq!(
        (
            second.state.as_str(),
            parse_child_root_id(&second.root_id),
            second.changes.is_empty()
        ),
        (CHILD_REPOSITORY_STATE, Some(("r-parent", "beta")), true)
    );
    assert!(
        second
            .branch
            .as_deref()
            .is_some_and(|b| b.ends_with(" (detached)"))
    );

    let capped = TestTempDir::new("sage-child-cap");
    for i in 0..(MAX_CHILD_REPOS + 2) {
        let dir = capped.path().join(format!("r{i:02}"));
        fs::create_dir_all(&dir).unwrap();
        init_fixture_git_repo(&dir);
    }
    let cap_res = rt.block_on(project_status(vec![(
        "r-cap".into(),
        Ok(Workspace::open("proj", "r-cap", capped.path()).unwrap()),
    )]));
    let names: Vec<_> = cap_res
        .child_repos
        .iter()
        .filter_map(|r| parse_child_root_id(&r.root_id).map(|(_, c)| c))
        .collect();
    assert_eq!(
        (names.len(), names.first().copied(), names.last().copied()),
        (MAX_CHILD_REPOS, Some("r00"), Some("r15"))
    );

    let budgeted = TestTempDir::new("sage-child-budget");
    for name in ["c1", "c2"] {
        let dir = budgeted.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        init_fixture_git_repo(&dir);
        for n in 0..200 {
            fs::write(dir.join(format!("f{n:03}.txt")), "x\n").unwrap();
        }
    }
    let bud_res = rt.block_on(project_status(vec![(
        "r-bud".into(),
        Ok(Workspace::open("proj", "r-bud", budgeted.path()).unwrap()),
    )]));
    assert_eq!(
        (
            bud_res
                .child_repos
                .iter()
                .map(|r| r.changes.len())
                .sum::<usize>(),
            bud_res.truncated
        ),
        (300, true)
    );

    let sub = alpha.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let broken = TestTempDir::new("sage-broken-git");
    fs::write(broken.path().join(".git"), "gitdir: /nonexistent/path\n").unwrap();
    for (id, path, needle) in [
        ("r-sub", sub.as_path(), "inside a parent Git repository"),
        ("r-broken", broken.path(), "gitdir"),
    ] {
        let st = rt.block_on(project_status(vec![(
            id.into(),
            Ok(Workspace::open("proj", id, path).unwrap()),
        )]));
        assert_eq!(
            (
                st.roots.len(),
                st.child_repos.len(),
                st.roots[0].state.as_str()
            ),
            (1, 0, "notRepository")
        );
        assert!(
            st.roots[0]
                .message
                .as_deref()
                .unwrap_or("")
                .contains(needle)
        );
    }
}

#[test]
fn large_untracked_file_does_not_starve_small_untracked_line_counts() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = TestTempDir::new("sage-untracked-fair");
    init_fixture_git_repo(dir.path());
    fs::write(
        dir.path().join("aaa_over_budget.json"),
        "x\n".repeat(5_500_000),
    )
    .unwrap();
    fs::write(dir.path().join("mid_600k.txt"), "a\n".repeat(310_000)).unwrap();
    fs::write(
        dir.path().join("zzz_small.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .unwrap();
    let st = rt
        .block_on(status(&Workspace::open("proj", "r1", dir.path()).unwrap()))
        .unwrap();
    let find = |p: &str| {
        st.changes
            .iter()
            .find(|c| c.resource.relative_path == p)
            .unwrap()
    };
    assert_eq!(
        (
            find("zzz_small.rs").additions,
            find("zzz_small.rs").deletions
        ),
        (Some(3), Some(0))
    );
    assert_eq!(
        (
            find("mid_600k.txt").additions,
            find("aaa_over_budget.json").additions
        ),
        (Some(310_000), None)
    );
}
