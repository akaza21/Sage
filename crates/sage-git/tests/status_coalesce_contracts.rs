//! Contracts for #1432 per-root single-flight status coalescing and two-phase
//! fast/deferred status refresh:
//! 1. Ten simultaneous `status()` callers across distinct `root_id`s pointing at
//!    the same canonical root share exactly one `git status` invocation and each
//!    receives its own `root_id` with full changes and numstat.
//! 2. Cold `status_fast()` returns branch + changes immediately while deferring
//!    cold numstat and ref metadata, and applying `complete_deferred_status()`
//!    matches a fresh `status()` call; warm `status_fast()` returns no deferred work.

use std::{fs, sync::Arc, time::Duration};

use sage_git::{
    apply_status_enrichment, command_log, complete_deferred_status,
    evict_status_cache_under_pressure, status, status_fast,
};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

fn seed_repo(prefix: &str, files: &[(&str, &str)]) -> TestTempDir {
    let dir = TestTempDir::new(prefix);
    init_fixture_git_repo(dir.path());
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
    run_fixture_git(dir.path(), &["add", "-A"]);
    run_fixture_git(dir.path(), &["commit", "-q", "-m", "seed"]);
    dir
}

#[test]
fn concurrent_per_root_status_calls_coalesce_to_one_git_invocation() {
    let dir = seed_repo("sage-git-coalesce", &[("tracked.txt", "before\n")]);
    fs::write(dir.join("tracked.txt"), "before\nafter\n").unwrap();
    fs::write(dir.join("untracked.txt"), "one\ntwo\n").unwrap();
    evict_status_cache_under_pressure();

    // Dedicated test binary: lock_waiters reflects only this test's root.
    let lock_path = dir.join(".git/index.lock");
    fs::write(&lock_path, "").unwrap();
    let mut lock_waiters = sage_git::process::subscribe_lock_waiters();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let results: Vec<_> = rt.block_on(async {
        let barrier = Arc::new(tokio::sync::Barrier::new(10));
        let tasks: Vec<_> = (0..10)
            .map(|i| {
                let root_id = if i % 2 == 0 { "agent" } else { "editor" };
                let ws = Workspace::open("proj", root_id, dir.path()).unwrap();
                let b = Arc::clone(&barrier);
                tokio::spawn(async move {
                    b.wait().await;
                    (root_id, status(&ws).await.unwrap())
                })
            })
            .collect();
        tokio::time::timeout(Duration::from_secs(5), lock_waiters.wait_for(|&n| n >= 1))
            .await
            .expect("coalesced status reached index.lock wait")
            .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            *lock_waiters.borrow(),
            1,
            "10 simultaneous callers on one root must coalesce to 1 git process"
        );
        fs::remove_file(&lock_path).unwrap();
        let mut out = Vec::with_capacity(tasks.len());
        for task in tasks {
            out.push(task.await.unwrap());
        }
        out
    });
    for (expected_id, st) in &results {
        assert_eq!(st.root_id, *expected_id);
        assert_eq!(st.changes.len(), 2);
        assert!(
            st.changes
                .iter()
                .all(|c| c.resource.root_id == *expected_id)
        );
        let tracked = st
            .changes
            .iter()
            .find(|c| c.resource.relative_path == "tracked.txt")
            .unwrap();
        assert_eq!((tracked.additions, tracked.deletions), (Some(1), Some(0)));
    }
}

#[test]
fn two_phase_status_defers_cold_numstat_and_converges_to_fresh_git() {
    let dir = seed_repo(
        "sage-git-two-phase",
        &[("keep.txt", "line1\n"), ("old_name.txt", "alpha\nbeta\n")],
    );
    run_fixture_git(dir.path(), &["mv", "old_name.txt", "new_name.txt"]);
    fs::write(dir.join("keep.txt"), "line1\nline2\n").unwrap();
    fs::write(dir.join("fresh.txt"), "a\nb\nc\n").unwrap();
    evict_status_cache_under_pressure();

    let ws = Workspace::open("proj", "root", dir.path()).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let log_rx = command_log::subscribe();
    let dir_name = dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let has_cmd = |sub: &str| {
        let prefix = format!("{dir_name}> git {sub}");
        log_rx
            .borrow()
            .iter()
            .any(|line| line.to_string().starts_with(&prefix))
    };

    let (mut fast, deferred) = rt.block_on(status_fast(&ws)).unwrap();
    assert!(has_cmd("status --branch"));
    assert!(
        !has_cmd("diff --numstat"),
        "phase 1 must defer cold numstat"
    );
    assert_eq!(fast.branch.as_deref(), Some("main"));
    assert_eq!(fast.changes.len(), 3);
    assert!(
        fast.changes
            .iter()
            .all(|c| c.additions.is_none() && c.deletions.is_none()),
        "cold phase 1 leaves line counts deferred"
    );
    let work = deferred.expect("cold repo returns deferred numstat/metadata work");
    assert!(work.needs_numstat() && work.needs_ref_metadata());

    let enrichment = rt.block_on(complete_deferred_status(&ws, &work)).unwrap();
    assert!(has_cmd("diff --numstat"), "phase 2 runs deferred numstat");
    apply_status_enrichment(&mut fast, enrichment);

    let full = rt.block_on(status(&ws)).unwrap();
    assert_eq!(fast.changes, full.changes);
    assert_eq!(fast.branches, full.branches);
    assert_eq!(fast.recent_commits, full.recent_commits);
    assert_eq!(fast.remotes, full.remotes);

    // Once warm, status_fast returns no deferred work and already includes numstat.
    let (warm_fast, warm_deferred) = rt.block_on(status_fast(&ws)).unwrap();
    assert!(warm_deferred.is_none());
    assert_eq!(warm_fast.changes, full.changes);
}
