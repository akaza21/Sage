use std::{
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
    root: &Path,
) -> (RepoStateService, Arc<Mutex<Vec<RepoStateEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let root = root.to_path_buf();
    let service = RepoStateService::new(RepoStateConfig {
        runtime: runtime.handle().clone(),
        roots: Arc::new(move |_| {
            Ok(vec![RootSpec {
                root_id: "root".into(),
                path: root.clone(),
            }])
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
    let (service, events) = service(&runtime, &root);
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
    let first: Vec<_> = waits
        .into_iter()
        .map(|wait| runtime.block_on(wait).unwrap().expect("snapshot"))
        .collect();
    assert_eq!(counts.count("status"), 1);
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
            RepoStateEvent::FilesChanged { .. }
            | RepoStateEvent::GitUnavailable { .. }
            | RepoStateEvent::PullRequestsChanged => None,
        })
        .collect();
    assert!(
        generations.windows(2).all(|pair| pair[0] < pair[1]),
        "{generations:?}"
    );
    assert!(!service.is_refreshing("p"));
}

#[test]
fn a_project_whose_folders_cannot_be_read_reports_the_end_of_its_check() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let service = RepoStateService::new(RepoStateConfig {
        runtime: runtime.handle().clone(),
        roots: Arc::new(|_| Err(std::io::Error::other("unreadable").into())),
        settings: None,
        gh: GhConfig::default(),
        events: Arc::new(move |event| sink.lock().unwrap().push(event)),
    });
    service.refresh("p", RefreshReason::ProjectActivated);
    let project_id = "p".to_owned();
    let ended = RepoStateEvent::GitUnavailable { project_id };
    test_wait::until("the check ends", || events.lock().unwrap().contains(&ended));
    assert!(!service.is_refreshing("p"));
}

#[test]
fn refreshes_wait_for_a_held_repository_and_then_run_once() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-held");
    let (service, _) = service(&runtime, &root);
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
    let (service, _) = service(&runtime, &root);
    let held = change_stamp(&root);
    runtime.block_on(service.refresh_and_wait("p", RefreshReason::ProjectActivated));
    let counts = GitCommandCounts::observe(&root);

    let refreshed = runtime.block_on(service.revalidate("p"));
    let now = change_stamp(&root);
    assert!(!refreshed, "stamp at the refresh {held:x}, now {now:x}");
    assert_eq!(counts.total(), counts.count("index refresh"));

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
    let (service, events) = service(&runtime, &root);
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
    let (service, events) = service(&runtime, &root);
    let mut on_disk = service.subscribe_files();
    service.watch_project(Some("no-git"));
    let noticed = (0..200).any(|round| {
        std::fs::write(root.join(format!("{round}.txt")), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        !events.lock().unwrap().is_empty()
    });
    assert!(noticed);
    let told = on_disk.try_recv().unwrap();
    let (path, change) = &told.files[0];
    assert!(path.starts_with(&told.root) && path.extension().is_some_and(|e| e == "txt"));
    assert_eq!(*change, sage_repo_state::FileChange::Created);
}

#[test]
fn refs_moved_outside_reach_a_checkout_and_its_linked_worktree() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let main = repo("repo-state-watch");
    let linked = sage_core::win32_path::simplified(&main.with_extension("wt"));
    let linked_path = linked.to_str().unwrap();
    git(&main, &["worktree", "add", "-q", "-b", "wt", linked_path]);
    for (index, root) in [&main, &linked].into_iter().enumerate() {
        let (service, _) = service(&runtime, root);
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
    let (service, _) = service(&runtime, &root);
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
    let linked = sage_core::win32_path::simplified(&normal.with_extension("wt"));
    let linked_path = linked.to_str().unwrap();
    git(&normal, &["worktree", "add", "-q", "-b", "wt", linked_path]);
    let nested = normal.join("nested");
    std::fs::create_dir_all(&nested).unwrap();

    let cases: [(&Path, Option<&str>, Option<String>); 4] = [
        (&normal, Some("main"), None),
        (&detached, None, Some(oid.trim()[..7].to_owned())),
        (&linked, Some("wt"), None),
        (&nested, None, None),
    ];
    for (root, branch, detached_at) in cases {
        let hint = branch_hint(root);
        let hint = hint.map_or((None, None), |h| (h.branch, h.detached_at));
        assert_eq!(hint, (branch.map(str::to_owned), detached_at), "{root:?}");
    }
}

#[test]
fn revalidate_refreshes_when_a_child_repo_commits_or_switches_branch() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let parent = sage_test_support::TestTempDir::new("repo-state-child-reval");
    let child = parent.path().join("svc");
    std::fs::create_dir_all(&child).unwrap();
    git(&child, &["init", "-q", "-b", "main"]);
    git(&child, &["config", "user.email", "a@b.c"]);
    git(&child, &["config", "user.name", "a"]);
    std::fs::write(child.join("a.txt"), "one\n").unwrap();
    git(&child, &["add", "."]);
    git(&child, &["commit", "-q", "-m", "init"]);

    let (svc, _) = service(&runtime, parent.path());
    let snap = runtime
        .block_on(svc.refresh_and_wait("p", RefreshReason::ProjectActivated))
        .unwrap();
    assert_eq!(snap.status.roots[0].state, "notRepository");
    assert_eq!(snap.status.child_repos.len(), 1);
    assert_eq!(snap.status.child_repos[0].branch.as_deref(), Some("main"));
    assert!(
        !runtime.block_on(svc.revalidate("p")),
        "clean child needs no refresh"
    );

    git(&child, &["switch", "-q", "-c", "feat/child"]);
    assert!(
        runtime.block_on(svc.revalidate("p")),
        "child branch switch must revalidate"
    );
    let after = svc.snapshot("p").unwrap();
    assert_eq!(
        after.status.child_repos[0].branch.as_deref(),
        Some("feat/child")
    );
}

#[test]
fn watch_git_gen_short_circuits_and_invalidates_with_staged_enrichment() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-watch-gen");
    refresh_index_for_good(&root);
    let (svc, events) = service(&runtime, &root);

    svc.watch_project(Some("watch-gen"));
    test_wait::until("complete watch generation ready", || {
        svc.git_watch_generation("watch-gen").is_some()
    });
    let initial_wgen = svc.git_watch_generation("watch-gen").unwrap();

    // Seed initial snapshot while watched; verify watch_git_gen captured.
    let first = runtime
        .block_on(svc.refresh_and_wait("watch-gen", RefreshReason::ProjectActivated))
        .unwrap();
    assert_eq!(first.watch_git_gen(), Some(initial_wgen));

    // 10 simultaneous non-forced refreshes on unchanged watch_git_gen + stamps
    // short-circuit with 0 `git status` spawns.
    let counts = GitCommandCounts::observe(&root);
    let reasons = [
        RefreshReason::ProjectActivated,
        RefreshReason::Focus,
        RefreshReason::TurnSettled,
    ];
    let waits: Vec<_> = (0..10)
        .map(|i| {
            let svc = svc.clone();
            let reason = reasons[i % reasons.len()];
            runtime.spawn(async move { svc.refresh_and_wait("watch-gen", reason).await })
        })
        .collect();
    for wait in waits {
        let snap = runtime.block_on(wait).unwrap().unwrap();
        assert_eq!(snap.generation, first.generation);
    }
    assert_eq!(
        counts.count("status"),
        0,
        "unchanged watch_git_gen must short-circuit without spawning git status"
    );

    // Explicit UserRefresh still executes real Git even when watch_git_gen is unchanged.
    let manual = runtime
        .block_on(svc.refresh_and_wait("watch-gen", RefreshReason::UserRefresh))
        .unwrap();
    assert_eq!(counts.count("status"), 1);
    assert!(manual.generation > first.generation);

    // Working-tree edit advances watch_git_gen, triggers a refresh, and converges
    // with deferred numstat populated on cold cache.
    sage_git::evict_status_cache_under_pressure();
    events.lock().unwrap().clear();
    std::fs::write(root.join("readme.txt"), "initial\nupdated line\n").unwrap();
    test_wait::until("working-tree edit updates snapshot with numstat", || {
        svc.git_watch_generation("watch-gen")
            .is_some_and(|g| g > initial_wgen)
            && svc.snapshot("watch-gen").is_some_and(|s| {
                s.generation > manual.generation
                    && s.status.roots[0]
                        .changes
                        .first()
                        .is_some_and(|c| c.additions.is_some())
            })
    });
    let after_edit = svc.snapshot("watch-gen").unwrap();
    assert_eq!(after_edit.status.roots[0].changes.len(), 1);
    assert!(!after_edit.status.roots[0].recent_commits.is_empty());

    // External branch switch invalidates immediately on Focus even before notify settles.
    git(&root, &["switch", "-q", "-c", "feat/watch-gen"]);
    let switched = runtime
        .block_on(svc.refresh_and_wait("watch-gen", RefreshReason::Focus))
        .unwrap();
    assert_eq!(
        switched.status.roots[0].branch.as_deref(),
        Some("feat/watch-gen")
    );
    svc.watch_project(None);
}

#[test]
fn watch_patches_path_index_incrementally_and_preserves_untouched_dirs() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let root = repo("repo-state-watch-patch");
    std::fs::create_dir_all(root.join("keep")).unwrap();
    std::fs::create_dir_all(root.join("work")).unwrap();
    std::fs::write(root.join("keep/steady.txt"), "keep\n").unwrap();
    std::fs::write(root.join("work/old.txt"), "old\n").unwrap();

    let (svc, _) = service(&runtime, &root);
    let pid = "watch-patch";
    svc.watch_project(Some(pid));
    test_wait::until("complete watch generation ready", || {
        svc.explorer_dir_generation(pid).is_some()
    });

    let inputs = sage_workspace::path_index::IndexInputs {
        project_id: pid.to_owned(),
        roots: vec![("root".into(), root.clone())],
        use_ignore_files: true,
        global_excludes: None,
        files_exclude: Vec::new(),
    };
    let query = |text: &str| {
        let q = sage_workspace::path_index::query::QuickOpenQuery {
            text,
            limit: 64,
            generation: None,
            session: 0,
            recent: &[],
            browse: false,
        };
        let ticket = sage_workspace::path_index::ticket();
        let sage_workspace::path_index::query::Outcome::Ready {
            results, readied, ..
        } = sage_workspace::path_index::query::run(&inputs, &q, ticket)
        else {
            panic!("expected ready path index query");
        };
        let paths: Vec<String> = results.into_iter().map(|r| r.relative_path).collect();
        (paths, readied.built)
    };

    let (initial, built_initial) = query("txt");
    assert!(built_initial);
    assert!(initial.iter().any(|p| p == "keep/steady.txt"));
    assert!(initial.iter().any(|p| p == "work/old.txt"));

    // Rename inside `work/`: watcher must patch PathIndex in place without forcing a full rebuild.
    std::fs::rename(root.join("work/old.txt"), root.join("work/renamed.txt")).unwrap();
    test_wait::until("renamed file patched into warm PathIndex", || {
        let (paths, built) = query("renamed");
        !built && paths.iter().any(|p| p == "work/renamed.txt")
    });
    let (after_rename, rebuilt_after_rename) = query("txt");
    assert!(
        !rebuilt_after_rename,
        "targeted watch patch must keep PathIndex warm without full rebuild"
    );
    assert!(after_rename.iter().any(|p| p == "keep/steady.txt"));
    assert!(after_rename.iter().any(|p| p == "work/renamed.txt"));
    assert!(!after_rename.iter().any(|p| p == "work/old.txt"));

    // Editing `.gitignore` must trigger safe invalidation and hide newly ignored files.
    std::fs::write(root.join(".gitignore"), "work/renamed.txt\n").unwrap();
    test_wait::until(".gitignore edit hides newly ignored file", || {
        let (paths, _) = query("renamed");
        !paths.iter().any(|p| p == "work/renamed.txt")
    });
    svc.watch_project(None);
    sage_workspace::path_index::forget_project(pid);
}
