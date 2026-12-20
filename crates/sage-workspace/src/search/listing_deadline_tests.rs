use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use sage_core::error::{AppError, AppResult};

use super::{
    SearchControl, WorkspaceSearchOptions,
    engine::{SearchEngine, TestClock},
    interactive_engine, search_globs, search_workspaces_with,
    test_support::request,
    types::{
        SearchLimitReason, SearchLimits, SearchRoot, SearchRootSource, SearchRootState,
        WorkspaceSearchRequest, WorkspaceSearchResponse,
    },
};
use crate::Workspace;

fn tree() -> PathBuf {
    let path = std::env::temp_dir().join(format!("sage-search-listing-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(path.join("slow")).unwrap();
    fs::write(path.join("a.txt"), "needle\n").unwrap();
    for file in 0..60 {
        fs::write(path.join(format!("slow/f{file:02}.txt")), "needle\n").unwrap();
    }
    path.canonicalize().unwrap()
}

fn search(
    engine: &SearchEngine,
    path: &Path,
    token: Option<String>,
) -> AppResult<WorkspaceSearchResponse> {
    engine.search(
        WorkspaceSearchRequest {
            continuation_token: token,
            ..request("needle")
        },
        vec![SearchRoot {
            root_id: "root-test".into(),
            root_name: "fixture".into(),
            source: SearchRootSource::Available(
                Workspace::open("project-test", "root-test", path).unwrap(),
            ),
        }],
    )
}

fn slow_engine(path: &Path, threads: usize) -> SearchEngine {
    let mut engine = SearchEngine::new(SearchLimits::default());
    engine.threads = threads;
    // Listing the whole folder would take six seconds, past the helper's
    // run deadline. Only this folder advances time, independent of scheduling.
    engine.test_clock = Some(
        TestClock::new(Duration::ZERO)
            .with_slow_listing(path.join("slow"), Duration::from_millis(100)),
    );
    engine
}

#[test]
fn listing_deadline_keeps_matches_and_a_usable_continuation() {
    let path = tree();
    for threads in [1, 2] {
        let engine = slow_engine(&path, threads);
        let started = engine.now();
        let first = search(&engine, &path, None).unwrap();
        assert_eq!(
            engine.time_since(started),
            Duration::from_secs(2),
            "listing did not stop at the phase deadline with {threads} threads"
        );
        assert!(first.truncated);
        assert_eq!(first.limit_reasons, [SearchLimitReason::Time]);
        assert_eq!(first.roots[0].state, SearchRootState::Partial);
        assert_eq!(first.roots[0].files_scanned, 1);
        assert_eq!(first.roots[0].error_count, 0);
        let found = first
            .matches
            .iter()
            .map(|found| found.resource.relative_path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(found, ["a.txt"]);
        let token = first
            .continuation_token
            .expect("partial matches can continue");

        let mut fast = SearchEngine::new(SearchLimits {
            max_duration: sage_test_support::test_wait::BUDGET,
            ..SearchLimits::default()
        });
        fast.threads = threads;
        let continued = search(&fast, &path, Some(token)).unwrap();
        assert!(!continued.truncated);
        assert!(continued.continuation_token.is_none());
        let found = continued
            .matches
            .into_iter()
            .map(|found| found.resource.relative_path)
            .collect::<Vec<_>>();
        let expected = (0..60)
            .map(|file| format!("slow/f{file:02}.txt"))
            .collect::<Vec<_>>();
        assert_eq!(found, expected);
    }
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn listing_deadline_bounds_continuation_replay() {
    let path = tree();
    let mut fast = SearchEngine::new(SearchLimits {
        max_results: 2,
        max_duration: sage_test_support::test_wait::BUDGET,
        ..SearchLimits::default()
    });
    fast.threads = 2;
    let first = search(&fast, &path, None).unwrap();
    assert_eq!(
        first.matches.last().unwrap().resource.relative_path,
        "slow/f00.txt"
    );
    let token = first.continuation_token.unwrap();
    for threads in [1, 2] {
        let engine = slow_engine(&path, threads);
        let started = engine.now();
        let error = search(&engine, &path, Some(token.clone())).unwrap_err();
        assert_eq!(
            engine.time_since(started),
            Duration::from_secs(2),
            "replay listing did not stop at the phase deadline with {threads} threads"
        );
        assert!(
            error
                .to_string()
                .contains("workspace search continuation is stale")
        );
    }
    fs::remove_dir_all(path).unwrap();
}

fn filtered_cold_tree() -> PathBuf {
    let path = std::env::temp_dir().join(format!("sage-search-cold-{}", uuid::Uuid::new_v4()));
    for (rel, body) in [
        (
            "apps/sage-gpui/src/shell/overview_sections.rs",
            "use SessionActivityState;\n",
        ),
        (
            "apps/sage-gpui/tests/unit.rs",
            "use SessionActivityState;\n",
        ),
        ("crates/nested/apps/deep.rs", "use SessionActivityState;\n"),
    ] {
        let file = path.join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }
    let cold_dir = path.join("crates/cold");
    fs::create_dir_all(&cold_dir).unwrap();
    for file in 0..25 {
        fs::write(
            cold_dir.join(format!("f{file:02}.rs")),
            "const X: u8 = 0;\n",
        )
        .unwrap();
    }
    path.canonicalize().unwrap()
}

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
    let ws = Workspace::open("project-test", "root-test", path).unwrap();
    let res = search_workspaces_with(
        "project-test",
        vec![ws],
        "SessionActivity",
        &options,
        &engine,
    )
    .map(|(hits, truncated)| {
        (
            hits.into_iter()
                .map(|h| h.resource.relative_path)
                .collect::<Vec<_>>(),
            truncated,
        )
    });
    (res, engine.time_since(started))
}

#[test]
fn cold_filtered_search_matches_warm_and_prunes_excluded_subtrees() {
    let path = filtered_cold_tree();
    let expected = [
        "crates/nested/apps/deep.rs",
        "apps/sage-gpui/src/shell/overview_sections.rs",
    ];
    for threads in [1, 2] {
        let ctrl = SearchControl::default();
        let (cold, cold_dt) = run_filtered(
            &path,
            threads,
            TestClock::new(Duration::ZERO)
                .with_slow_listing(path.join("crates/cold"), Duration::from_millis(100)),
            &ctrl,
        );
        let (cold_paths, cold_trunc) = cold.unwrap();
        assert_eq!(cold_dt, Duration::from_millis(2_500));
        assert!(!cold_trunc && cold_paths == expected);

        let (warm, _) = run_filtered(&path, threads, TestClock::new(Duration::ZERO), &ctrl);
        assert_eq!(warm.unwrap(), (cold_paths, false));

        let (pruned, pruned_dt) = run_filtered(
            &path,
            threads,
            TestClock::new(Duration::ZERO)
                .with_slow_listing(path.join("apps/sage-gpui/tests"), Duration::from_secs(20)),
            &ctrl,
        );
        assert_eq!(pruned_dt, Duration::ZERO);
        assert_eq!(pruned.unwrap().0, expected);
    }
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn cold_filtered_search_aborts_promptly_when_cancelled() {
    let path = filtered_cold_tree();
    for threads in [1, 2] {
        let ctrl = SearchControl::default();
        let (res, elapsed) = run_filtered(
            &path,
            threads,
            TestClock::new(Duration::ZERO)
                .with_slow_listing(path.join("crates/cold"), Duration::from_millis(100))
                .cancel_after_slow_entries(ctrl.clone(), 3),
            &ctrl,
        );
        assert!(matches!(res, Err(AppError::TaskInterrupted(_))));
        assert_eq!(elapsed, Duration::from_millis(300));
    }
    fs::remove_dir_all(path).unwrap();
}
