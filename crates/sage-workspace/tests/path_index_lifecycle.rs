use std::{
    fs,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::path_index::{
    self, IndexInputs, MAX_CACHED_INDEX_PROJECTS,
    query::{Outcome, QuickOpenQuery},
};

static INDEX_TEST_LOCK: Mutex<()> = Mutex::new(());

fn inputs_for(project_id: &str, dir: &TestTempDir) -> IndexInputs {
    IndexInputs {
        project_id: project_id.to_owned(),
        roots: vec![("root-a".into(), dir.canonicalize().unwrap())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: None,
    }
}

fn query_once(inputs: &IndexInputs, text: &str, session: u64) -> (usize, bool, bool) {
    path_index::focus_project(&inputs.project_id);
    let ticket = path_index::ticket();
    let q = QuickOpenQuery {
        text,
        limit: 50,
        generation: None,
        session,
        recent: &[],
        browse: false,
    };
    let Outcome::Ready {
        results,
        truncated,
        readied,
        ..
    } = path_index::query::run(inputs, &q, ticket)
    else {
        panic!("query unexpectedly superseded");
    };
    (results.len(), readied.built, truncated)
}

#[test]
fn lru_cache_retains_projects_invalidates_on_dirty_and_evicts_on_idle() {
    let _turn = INDEX_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut dirs = Vec::new();
    let mut projects = Vec::new();
    for idx in 0..=MAX_CACHED_INDEX_PROJECTS {
        let dir = TestTempDir::new("sage-path-index-lru");
        fs::write(dir.join(format!("file_{idx}.rs")), "fn f() {}\n").unwrap();
        let pid = format!("lru-proj-{idx}");
        projects.push(inputs_for(&pid, &dir));
        dirs.push(dir);
    }

    // Build first MAX_CACHED_INDEX_PROJECTS projects; clean re-query serves from cache (built == false).
    for (idx, inputs) in projects[..MAX_CACHED_INDEX_PROJECTS].iter().enumerate() {
        let (count, built, _) = query_once(inputs, &format!("file_{idx}"), 1);
        assert_eq!(count, 1);
        assert!(built);
    }
    for (idx, inputs) in projects[..MAX_CACHED_INDEX_PROJECTS].iter().enumerate() {
        let (count, built, _) = query_once(inputs, &format!("file_{idx}"), 99);
        assert_eq!(count, 1);
        assert!(!built, "clean project {idx} should not re-walk");
    }

    // Opening one more project evicts the LRU (project 0), while project 1 remains cached.
    let (_, built_extra, _) = query_once(&projects[MAX_CACHED_INDEX_PROJECTS], "file_", 2);
    assert!(built_extra);
    assert!(!query_once(&projects[1], "file_1", 3).1);
    assert!(query_once(&projects[0], "file_0", 4).1);

    // Dirty invalidation picks up a newly created file on the next query.
    fs::write(dirs[1].join("brand_new_target.rs"), "fn n() {}\n").unwrap();
    path_index::invalidate_project(&projects[1].project_id);
    let (hits, rebuilt, _) = query_once(&projects[1], "brand_new_target", 5);
    assert_eq!(hits, 1);
    assert!(rebuilt);

    // Idle eviction drops stale entries cleanly.
    let evicted = path_index::evict_if_idle_after(
        Instant::now() + Duration::from_secs(600),
        Duration::from_secs(60),
    );
    assert!(evicted >= 1);
    assert!(query_once(&projects[1], "brand_new_target", 6).1);

    for inputs in &projects {
        path_index::forget_project(&inputs.project_id);
    }
}

#[test]
fn large_flat_directory_query_stays_bounded() {
    let _turn = INDEX_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let dir = TestTempDir::new("sage-path-index-flat");
    for idx in 0..800 {
        fs::write(dir.join(format!("item_{idx:04}.txt")), "").unwrap();
    }
    let inputs = inputs_for("flat-proj", &dir);
    let (count, built, truncated) = query_once(&inputs, "item_", 1);
    assert!(built);
    assert!(!truncated);
    assert_eq!(count, 50);
    path_index::forget_project(&inputs.project_id);
}

#[test]
fn cancelled_walk_never_caches_partial_index_and_unwatched_cache_expires() {
    let _turn = INDEX_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let dir = TestTempDir::new("sage-path-index-cancel");
    let total = 1_500_usize;
    for folder in 0..30 {
        let sub = dir.join(format!("dir_{folder:02}"));
        fs::create_dir_all(&sub).unwrap();
        for file in 0..50 {
            fs::write(sub.join(format!("f_{file:02}.rs")), "").unwrap();
        }
    }
    let inputs = inputs_for("cancel-proj", &dir);
    path_index::focus_project(&inputs.project_id);

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let invalidator = std::thread::spawn({
        let pid = inputs.project_id.clone();
        let stop = std::sync::Arc::clone(&stop);
        move || {
            for _ in 0..20 {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                path_index::invalidate_project(&pid);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
    let ticket = path_index::ticket();
    let q = QuickOpenQuery {
        text: "",
        limit: 50,
        generation: None,
        session: 1,
        recent: &[],
        browse: true,
    };
    if let Outcome::Ready {
        files, truncated, ..
    } = path_index::query::run(&inputs, &q, ticket)
    {
        assert!(!truncated);
        assert_eq!(
            files, total,
            "cancelled walk must never return partial list"
        );
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    invalidator.join().unwrap();

    // Subsequent query must never observe a cached partial entry.
    let Outcome::Ready {
        files, truncated, ..
    } = path_index::query::run(&inputs, &q, path_index::ticket())
    else {
        panic!("subsequent query unexpectedly superseded");
    };
    assert!(!truncated);
    assert_eq!(files, total);

    // Without a running watcher, repeated queries resetting last_used do not keep stale entries.
    path_index::set_watched(&inputs.project_id, false);
    fs::write(dir.join("added_unwatched.rs"), "").unwrap();
    for _ in 0..5 {
        let _ = query_once(&inputs, "f_00", 2);
        std::thread::sleep(Duration::from_millis(450));
    }
    let (hits, rebuilt, _) = query_once(&inputs, "added_unwatched", 3);
    assert!(
        rebuilt,
        "unwatched cache must expire despite recent queries"
    );
    assert_eq!(hits, 1);

    // Watched project stays cached across idle intervals < 180s.
    path_index::set_watched(&inputs.project_id, true);
    let _ = query_once(&inputs, "added_unwatched", 4);
    std::thread::sleep(Duration::from_millis(2_100));
    let (hits, rebuilt_watched, _) = query_once(&inputs, "added_unwatched", 5);
    assert!(!rebuilt_watched, "watched index must remain cached");
    assert_eq!(hits, 1);

    // Pressure-mode eviction tightens idle threshold from 180s to 30s without evicting calm projects.
    let future = Instant::now() + Duration::from_secs(45);
    assert_eq!(path_index::evict_if_idle_with_pressure(future, false), 0);
    assert!(path_index::evict_if_idle_with_pressure(future, true) >= 1);
    assert!(query_once(&inputs, "added_unwatched", 6).1);

    path_index::set_watched(&inputs.project_id, false);
    path_index::forget_project(&inputs.project_id);
}
