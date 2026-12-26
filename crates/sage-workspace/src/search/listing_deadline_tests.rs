use std::{fs, path::Path, time::Duration};

use sage_core::error::{AppError, AppResult};
use sage_test_support::temp_dir::TestTempDir;

use super::{
    SearchControl, WorkspaceSearchOptions, engine::TestClock, interactive_engine, search_globs,
    search_workspaces_with,
};
use crate::Workspace;

fn tree() -> TestTempDir {
    let path = TestTempDir::new_canonical("sage-search-listing");
    fs::create_dir_all(path.join("slow")).unwrap();
    fs::write(path.join("a.txt"), "needle\n").unwrap();
    for file in 0..60 {
        fs::write(path.join(format!("slow/f{file:02}.txt")), "needle\n").unwrap();
    }
    path
}

#[test]
fn listing_stops_at_the_deadline_and_keeps_what_was_found() {
    let path = tree();
    for threads in [1, 2] {
        let mut engine = interactive_engine(&SearchControl::default());
        engine.threads = threads;
        engine.test_clock =
            Some(TestClock::new().with_slow_listing(path.join("slow"), Duration::from_millis(500)));
        let started = engine.now();
        let workspace = Workspace::open("project-test", "root-test", &path).unwrap();
        let options = WorkspaceSearchOptions::default();
        let (found, truncated) =
            search_workspaces_with(&[workspace], "needle", &options, &engine).unwrap();
        assert_eq!(engine.time_since(started), Duration::from_secs(10));
        assert!(truncated, "{threads} threads");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].resource.relative_path, "a.txt");
    }
}

fn filtered_cold_tree() -> TestTempDir {
    let path = TestTempDir::new_canonical("sage-search-cold");
    let write = |relative: &str, text: &str| {
        let file = path.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write("apps/app/src/deep/sections.rs", "use SessionActivity;\n");
    write("apps/app/tests/unit.rs", "use SessionActivity;\n");
    write("crates/nested/apps/deep.rs", "use SessionActivity;\n");
    for file in 0..25 {
        write(&format!("crates/cold/f{file:02}.rs"), "const X: u8 = 0;\n");
    }
    path
}

/// Searches the apps folders, not their tests, and returns the time it took on `clock`.
fn run_filtered(
    path: &Path,
    threads: usize,
    clock: TestClock,
    control: &SearchControl,
) -> (AppResult<(Vec<String>, bool)>, Duration) {
    let (include_patterns, exclude_patterns) = search_globs("apps/**", "tests/**");
    let options = WorkspaceSearchOptions {
        include_patterns,
        exclude_patterns,
        ..Default::default()
    };
    let mut engine = interactive_engine(control);
    engine.threads = threads;
    engine.test_clock = Some(clock);
    let started = engine.now();
    let workspace = Workspace::open("project-test", "root-test", path).unwrap();
    let result = search_workspaces_with(&[workspace], "SessionActivity", &options, &engine).map(
        |(hits, truncated)| {
            let paths = hits.into_iter().map(|hit| hit.resource.relative_path);
            (paths.collect(), truncated)
        },
    );
    (result, engine.time_since(started))
}

fn clock_with_slow(folder: std::path::PathBuf, per_entry: Duration) -> TestClock {
    TestClock::new().with_slow_listing(folder, per_entry)
}

#[test]
fn filtered_search_lists_slow_folders_fully_and_never_enters_excluded_ones() {
    let path = filtered_cold_tree();
    let expected = [
        "crates/nested/apps/deep.rs",
        "apps/app/src/deep/sections.rs",
    ];
    for threads in [1, 2] {
        for (slow, per_entry, expected_time) in [
            (
                "crates/cold",
                Duration::from_millis(100),
                Duration::from_millis(2_500),
            ),
            ("apps/app/tests", Duration::from_secs(20), Duration::ZERO),
        ] {
            let clock = clock_with_slow(path.join(slow), per_entry);
            let (result, elapsed) = run_filtered(&path, threads, clock, &SearchControl::default());
            let (paths, truncated) = result.unwrap();
            assert_eq!(paths, expected, "{slow}, {threads} threads");
            assert!(!truncated, "{slow}, {threads} threads");
            assert_eq!(elapsed, expected_time, "{slow}, {threads} threads");
        }
    }
}

#[test]
fn cold_filtered_search_aborts_promptly_when_cancelled() {
    let path = filtered_cold_tree();
    for threads in [1, 2] {
        let control = SearchControl::default();
        let clock = clock_with_slow(path.join("crates/cold"), Duration::from_millis(100))
            .cancel_after_slow_entries(control.clone(), 3);
        let (result, elapsed) = run_filtered(&path, threads, clock, &control);
        assert!(matches!(result, Err(AppError::TaskInterrupted(_))));
        assert_eq!(elapsed, Duration::from_millis(300));
    }
}
