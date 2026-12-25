use std::{
    fs,
    time::{Duration, Instant},
};

use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::path_index::{
    self, IndexInputs, MAX_CACHED_INDEX_PROJECTS,
    query::{Outcome, QuickOpenQuery},
};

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
