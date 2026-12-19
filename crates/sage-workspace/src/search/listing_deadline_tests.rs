use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use sage_core::error::AppResult;

use super::{
    SearchControl,
    engine::{SearchEngine, TestClock},
    interactive_search_limits, search_globs,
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
    let path = std::env::temp_dir().join(format!(
        "sage-search-cold-filtered-{}",
        uuid::Uuid::new_v4()
    ));
    let shell_dir = path
        .join("apps")
        .join("sage-gpui")
        .join("src")
        .join("shell");
    let app_tests_dir = path.join("apps").join("sage-gpui").join("tests");
    let cold_dir = path.join("crates").join("cold");
    let nested_apps_dir = path.join("crates").join("nested").join("apps");
    for dir in [&shell_dir, &app_tests_dir, &cold_dir, &nested_apps_dir] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        shell_dir.join("overview_sections.rs"),
        "use SessionActivityState;\n",
    )
    .unwrap();
    fs::write(app_tests_dir.join("unit.rs"), "use SessionActivityState;\n").unwrap();
    fs::write(
        nested_apps_dir.join("deep.rs"),
        "use SessionActivityState;\n",
    )
    .unwrap();
    for file in 0..25 {
        fs::write(
            cold_dir.join(format!("f{file:02}.rs")),
            "const UNRELATED: usize = 0;\n",
        )
        .unwrap();
    }
    path.canonicalize().unwrap()
}

fn filtered_search(
    engine: &SearchEngine,
    path: &Path,
    include: &str,
    exclude: &str,
) -> AppResult<WorkspaceSearchResponse> {
    let (include_patterns, exclude_patterns) = search_globs(include, exclude);
    engine.search(
        WorkspaceSearchRequest {
            include_patterns,
            exclude_patterns,
            use_ignore_files: true,
            ..request("SessionActivity")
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

fn match_paths(response: &WorkspaceSearchResponse) -> Vec<&str> {
    response
        .matches
        .iter()
        .map(|found| found.resource.relative_path.as_str())
        .collect()
}

#[test]
fn cold_filtered_search_matches_warm_and_prunes_excluded_subtrees() {
    let path = filtered_cold_tree();
    let cold_dir = path.join("crates").join("cold");
    let excluded_dir = path.join("apps").join("sage-gpui").join("tests");
    let expected_unanchored = [
        "crates/nested/apps/deep.rs",
        "apps/sage-gpui/src/shell/overview_sections.rs",
    ];

    for threads in [1, 2] {
        let mut cold_engine = SearchEngine::new(interactive_search_limits());
        cold_engine.threads = threads;
        cold_engine.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(cold_dir.clone(), Duration::from_millis(100)),
        );
        let started = cold_engine.now();
        let cold = filtered_search(&cold_engine, &path, "apps/**", "tests/**").unwrap();
        assert_eq!(
            cold_engine.time_since(started),
            Duration::from_millis(2_500),
            "cold filtered walk should traverse crates/cold with {threads} threads"
        );
        assert!(!cold.truncated);
        assert!(cold.limit_reasons.is_empty());
        assert_eq!(cold.roots[0].state, SearchRootState::Complete);
        assert_eq!(match_paths(&cold), expected_unanchored);

        let mut warm_engine = SearchEngine::new(interactive_search_limits());
        warm_engine.threads = threads;
        warm_engine.test_clock = Some(TestClock::new(Duration::ZERO));
        let warm = filtered_search(&warm_engine, &path, "apps/**", "tests/**").unwrap();
        assert!(!warm.truncated);
        assert!(warm.limit_reasons.is_empty());
        assert_eq!(match_paths(&warm), match_paths(&cold));

        let mut pruned_exclude = SearchEngine::new(interactive_search_limits());
        pruned_exclude.threads = threads;
        pruned_exclude.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(excluded_dir.clone(), Duration::from_secs(20)),
        );
        let started = pruned_exclude.now();
        let exclude_resp = filtered_search(&pruned_exclude, &path, "apps/**", "tests/**").unwrap();
        assert_eq!(
            pruned_exclude.time_since(started),
            Duration::ZERO,
            "excluded subtree must not be entered with {threads} threads"
        );
        assert!(!exclude_resp.truncated);
        assert_eq!(match_paths(&exclude_resp), expected_unanchored);

        let mut anchored = SearchEngine::new(interactive_search_limits());
        anchored.threads = threads;
        anchored.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(cold_dir.clone(), Duration::from_secs(20)),
        );
        let started = anchored.now();
        let anchored_resp = filtered_search(&anchored, &path, "./apps/**", "tests/**").unwrap();
        assert_eq!(
            anchored.time_since(started),
            Duration::ZERO,
            "root-anchored include must prune sibling subtrees with {threads} threads"
        );
        assert!(!anchored_resp.truncated);
        assert_eq!(
            match_paths(&anchored_resp),
            ["apps/sage-gpui/src/shell/overview_sections.rs"]
        );
    }
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn cold_filtered_search_aborts_promptly_when_cancelled() {
    let path = filtered_cold_tree();
    let cold_dir = path.join("crates").join("cold");

    for threads in [1, 2] {
        let control = SearchControl::default();
        let mut engine = SearchEngine::new(interactive_search_limits());
        engine.threads = threads;
        engine.control = control.clone();
        engine.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(cold_dir.clone(), Duration::from_millis(100))
                .cancel_after_slow_entries(control.clone(), 3),
        );
        let started = engine.now();
        let response = filtered_search(&engine, &path, "apps/**", "tests/**").unwrap();
        assert!(control.is_cancelled());
        assert_eq!(
            engine.time_since(started),
            Duration::from_millis(300),
            "cancelled cold listing did not stop immediately with {threads} threads"
        );
        assert!(response.matches.is_empty());
        assert!(response.limit_reasons.is_empty());
        assert_eq!(response.roots[0].state, SearchRootState::Partial);
    }
    fs::remove_dir_all(path).unwrap();
}
