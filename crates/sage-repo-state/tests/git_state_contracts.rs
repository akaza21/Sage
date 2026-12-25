//! Contracts (real Git CLI, real `RepoStateService`, no mocks):
//! 1. Concurrent refreshes of one project coalesce into one `git status`, and
//!    every stored snapshot carries a strictly greater generation.
//! 2. Focus revalidation spawns no Git while `change_stamp` is unchanged and
//!    picks up an external commit/checkout once it moves.
//! 3. A branch diff runs the same Git commands for one file and for fifty.
//! 4. Branch hints read `HEAD` without Git for normal, detached and linked
//!    worktree checkouts, and give none for a folder nested in a repository.
//! 5. A ref moved by an outside Git refreshes a watched checkout and a watched
//!    linked worktree, whose refs live outside its own folder.
//! 6. Another program switches branches while Sage reads the repository, and Sage follows.
//! 7. A file added by another program is noticed in a folder without Git.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use sage_git::{
    change_stamp::change_stamp,
    process::GitCommandCounts,
    test_fixture::{committed_repository, git, git_stdout},
};
use sage_repo_state::{
    GhConfig, RefreshReason, RepoStateConfig, RepoStateEvent, RepoStateService, RootSpec,
    branch_hint,
};
use sage_test_support::{temp_dir::TestTempDir, test_wait};

fn service(
    runtime: &tokio::runtime::Runtime,
    roots: HashMap<String, PathBuf>,
) -> (RepoStateService, Arc<Mutex<Vec<RepoStateEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let service = RepoStateService::new(RepoStateConfig {
        runtime: runtime.handle().clone(),
        roots: Arc::new(move |project_id: &str| {
            Ok(roots
                .get(project_id)
                .map(|path| {
                    vec![RootSpec {
                        root_id: "root".into(),
                        path: path.clone(),
                    }]
                })
                .unwrap_or_default())
        }),
        settings: None,
        gh: GhConfig::default(),
        events: Arc::new(move |event| sink.lock().unwrap().push(event)),
    });
    (service, events)
}

fn repo(prefix: &str) -> PathBuf {
    let root = committed_repository(prefix, "initial");
    git(&root, &["branch", "-M", "main"]);
    root.canonicalize().unwrap()
}

fn refresh_index_for_good(root: &Path) {
    let file = std::fs::File::options()
        .write(true)
        .open(root.join("readme.txt"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    drop(file);
    git(root, &["update-index", "-q", "--refresh"]);
    let fresh = change_stamp(root);
    git(root, &["update-index", "-q", "--refresh"]);
    assert_eq!(change_stamp(root), fresh, "a fresh index is not rewritten");
}

#[test]
fn concurrent_refreshes_coalesce_and_generations_only_grow() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-coalesce");
    std::fs::write(root.join("readme.txt"), "edited\n").unwrap();
    let (service, events) = service(&runtime, HashMap::from([("p".into(), root.clone())]));
    let counts = GitCommandCounts::observe(&root);

    let waits: Vec<_> = (0..8)
        .map(|_| {
            let service = service.clone();
            runtime.spawn(async move {
                service
                    .refresh_and_wait("p", RefreshReason::UserRefresh)
                    .await
            })
        })
        .collect();
    let first = runtime.block_on(async {
        let mut snapshots = Vec::new();
        for wait in waits {
            snapshots.push(wait.await.unwrap().expect("snapshot"));
        }
        snapshots
    });
    assert_eq!(
        counts.count("status"),
        1,
        "eight concurrent refreshes run one git status"
    );
    assert!(first.iter().all(|s| s.generation == first[0].generation));
    assert_eq!(first[0].status.roots[0].branch.as_deref(), Some("main"));
    assert_eq!(first[0].status.roots[0].changes.len(), 1);

    let second = runtime
        .block_on(service.refresh_and_wait("p", RefreshReason::GitMutation))
        .unwrap();
    assert!(second.generation > first[0].generation);
    let generations: Vec<u64> = events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            RepoStateEvent::GitChanged { generation, .. } => Some(*generation),
            RepoStateEvent::FilesChanged { .. } | RepoStateEvent::PullRequestsChanged => None,
        })
        .collect();
    assert!(
        generations.windows(2).all(|pair| pair[0] < pair[1]),
        "{generations:?}"
    );
    assert!(!service.is_refreshing("p"));
}

#[test]
fn refreshes_wait_for_a_held_repository_and_then_run_once() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-held");
    let (service, _) = service(&runtime, HashMap::from([("p".into(), root.clone())]));
    let counts = GitCommandCounts::observe(&root);
    let (outer, inner) = (service.hold_refresh("p"), service.hold_refresh("p"));
    let waits = [RefreshReason::UserRefresh, RefreshReason::GitMutation].map(|reason| {
        let service = service.clone();
        runtime.spawn(async move { service.refresh_and_wait("p", reason).await })
    });
    drop(inner);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(counts.count("status"), 0);
    drop(outer);
    for wait in waits {
        assert!(runtime.block_on(wait).unwrap().is_some());
    }
    assert_eq!(counts.count("status"), 1);
}

#[test]
fn a_branch_diff_runs_the_same_git_commands_for_any_number_of_files() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("branch-diff-commands");
    git(&root, &["checkout", "-q", "-b", "feature"]);
    let workspace = sage_workspace::Workspace::open("p", "root", &root).unwrap();
    let commands_for = |files: usize| {
        for file in 0..files {
            std::fs::write(root.join(format!("{file}.rs")), "pub fn new() {}\n").unwrap();
        }
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "files"]);
        let counts = GitCommandCounts::observe(&root);
        let since_main = sage_git::branch_diff::files_since_base(&workspace, "main", "HEAD");
        let (changes, _) = runtime.block_on(since_main).unwrap();
        assert_eq!(changes.len(), files);
        counts.total()
    };
    commands_for(1);
    assert_eq!(commands_for(2), commands_for(50));
}

#[test]
fn focus_revalidation_is_spawn_free_until_the_stamp_moves() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-stamp");
    refresh_index_for_good(&root);
    let (service, _) = service(&runtime, HashMap::from([("p".into(), root.clone())]));
    let held = change_stamp(&root);
    runtime.block_on(service.refresh_and_wait("p", RefreshReason::ProjectActivated));
    let counts = GitCommandCounts::observe(&root);

    let refreshed = runtime.block_on(service.revalidate("p"));
    let now = change_stamp(&root);
    assert!(!refreshed, "stamp at the refresh {held:x}, now {now:x}");
    let started = counts.total();
    assert!(
        started <= counts.count("update-index"),
        "an unchanged stamp starts no Git but the earlier index refresh"
    );

    // A checkout made outside Sage (the fixture spawns its own Git, uncounted).
    drop(counts);
    git(&root, &["checkout", "-q", "-b", "feature/outside"]);
    let counts = GitCommandCounts::observe(&root);
    assert!(runtime.block_on(service.revalidate("p")));
    assert_eq!(counts.count("status"), 1);
    let snapshot = service.snapshot("p").unwrap();
    assert_eq!(
        snapshot.status.roots[0].branch.as_deref(),
        Some("feature/outside")
    );
    assert_eq!(
        service.project_branch_hint("p").unwrap().branch.as_deref(),
        Some("feature/outside")
    );
}

#[test]
fn a_watch_that_leaves_git_alone_still_reports_changed_files() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-files-only");
    let (service, events) = service(
        &runtime,
        HashMap::from([("files-only".into(), root.clone())]),
    );
    let counts = GitCommandCounts::observe(&root);
    service.refresh_git_on_file_changes(false);
    service.watch_project(Some("files-only"));
    let write_until = |seen: fn(&RepoStateEvent) -> bool| {
        (0..200).any(|round| {
            std::fs::write(root.join("readme.txt"), format!("{round}\n")).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
            events.lock().unwrap().iter().any(seen)
        })
    };
    assert!(write_until(|e| matches!(
        e,
        RepoStateEvent::FilesChanged { .. }
    )));
    assert_eq!(counts.count("status"), 0);
    service.refresh_git_on_file_changes(true);
    assert!(write_until(|e| matches!(
        e,
        RepoStateEvent::GitChanged { .. }
    )));
}

#[test]
fn a_file_added_outside_is_noticed_in_a_folder_without_git() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = TestTempDir::new("repo-state-no-git");
    let roots = HashMap::from([("no-git".into(), root.to_path_buf())]);
    let (service, events) = service(&runtime, roots);
    service.watch_project(Some("no-git"));
    let noticed = (0..200).any(|round| {
        std::fs::write(root.join(format!("{round}.txt")), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        !events.lock().unwrap().is_empty()
    });
    assert!(noticed);
}

#[test]
fn refs_moved_outside_reach_a_checkout_and_its_linked_worktree() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let main = repo("repo-state-watch");
    let linked = sage_core::win32_path::simplified(&main.with_extension("wt"));
    let linked_path = linked.to_str().unwrap();
    git(&main, &["worktree", "add", "-q", "-b", "wt", linked_path]);
    for (index, root) in [&main, &linked].into_iter().enumerate() {
        let (service, _) = service(&runtime, HashMap::from([("p".into(), root.clone())]));
        runtime.block_on(service.refresh_and_wait("p", RefreshReason::ProjectActivated));
        let before = service.snapshot("p").unwrap().generation;
        service.watch_project(Some("p"));
        let noticed = (0..20).any(|attempt| {
            git(&main, &["branch", &format!("made/{index}/{attempt}")]);
            std::thread::sleep(std::time::Duration::from_millis(500));
            service.snapshot("p").unwrap().generation > before
        });
        assert!(noticed, "a new branch never reached {}", root.display());
        service.watch_project(None);
    }
}

#[test]
fn another_program_can_switch_branches_while_sage_reads_and_follows() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-switches");
    git(&root, &["branch", "other"]);
    let (service, _) = service(&runtime, HashMap::from([("switches".into(), root.clone())]));
    service.watch_project(Some("switches"));
    let workspace = sage_workspace::Workspace::open("p", "root", &root).unwrap();
    let reads = runtime.spawn(async move {
        loop {
            sage_git::status(&workspace).await.unwrap();
        }
    });
    for round in 0..40 {
        git(&root, &["switch", "-q", ["other", "main"][round % 2]]);
    }
    reads.abort();
    git(&root, &["switch", "-q", "other"]);
    test_wait::until("the last branch", || {
        let snapshot = service.snapshot("switches");
        snapshot.is_some_and(|seen| seen.status.roots[0].branch.as_deref() == Some("other"))
    });
}

#[test]
fn branch_hints_read_head_without_git() {
    let normal = repo("repo-state-hint");
    let detached = repo("repo-state-detached");
    let oid = git_stdout(&detached, &["rev-parse", "HEAD"]);
    git(&detached, &["checkout", "-q", "--detach"]);
    let linked = std::env::temp_dir().join(format!(
        "{}-wt",
        normal.file_name().unwrap().to_string_lossy()
    ));
    git(
        &normal,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-branch",
            linked.to_str().unwrap(),
        ],
    );
    let nested = normal.join("nested");
    std::fs::create_dir_all(&nested).unwrap();

    let cases: [(&Path, Option<&str>, Option<String>); 4] = [
        (&normal, Some("main"), None),
        (&detached, None, Some(oid.trim()[..7].to_owned())),
        (&linked, Some("wt-branch"), None),
        (&nested, None, None),
    ];
    for (root, branch, detached_at) in cases {
        let hint = branch_hint(root);
        assert_eq!(
            hint.as_ref().and_then(|h| h.branch.as_deref()),
            branch,
            "{root:?}"
        );
        assert_eq!(hint.and_then(|h| h.detached_at), detached_at, "{root:?}");
    }
}
