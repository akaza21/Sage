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
    let files = [
        (
            "apps/sage-gpui/src/shell/overview_sections.rs",
            "use SessionActivityState;\n",
        ),
        (
            "apps/sage-gpui/tests/unit.rs",
            "use SessionActivityState;\n",
        ),
        ("crates/nested/apps/deep.rs", "use SessionActivityState;\n"),
    ];
    for (rel, body) in files {
        let file = path.join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }
    let cold_dir = path.join("crates").join("cold");
    fs::create_dir_all(&cold_dir).unwrap();
    for file in 0..25 {
        fs::write(
            cold_dir.join(format!("f{file:02}.rs")),
            "const X: usize = 0;\n",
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
    let expected = [
        "crates/nested/apps/deep.rs",
        "apps/sage-gpui/src/shell/overview_sections.rs",
    ];

    for threads in [1, 2] {
        let mut cold = SearchEngine::new(interactive_search_limits());
        cold.threads = threads;
        cold.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(cold_dir.clone(), Duration::from_millis(100)),
        );
        let started = cold.now();
        let cold_resp = filtered_search(&cold, &path, "apps/**", "tests/**").unwrap();
        assert_eq!(cold.time_since(started), Duration::from_millis(2_500));
        assert!(!cold_resp.truncated && cold_resp.limit_reasons.is_empty());
        assert_eq!(match_paths(&cold_resp), expected);

        let mut warm = SearchEngine::new(interactive_search_limits());
        warm.threads = threads;
        warm.test_clock = Some(TestClock::new(Duration::ZERO));
        let warm_resp = filtered_search(&warm, &path, "apps/**", "tests/**").unwrap();
        assert!(!warm_resp.truncated && match_paths(&warm_resp) == match_paths(&cold_resp));

        let mut pruned = SearchEngine::new(interactive_search_limits());
        pruned.threads = threads;
        pruned.test_clock = Some(
            TestClock::new(Duration::ZERO)
                .with_slow_listing(excluded_dir.clone(), Duration::from_secs(20)),
        );
        let started = pruned.now();
        let pruned_resp = filtered_search(&pruned, &path, "apps/**", "tests/**").unwrap();
        assert_eq!(pruned.time_since(started), Duration::ZERO);
        assert!(!pruned_resp.truncated && match_paths(&pruned_resp) == expected);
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
        assert_eq!(engine.time_since(started), Duration::from_millis(300));
        assert!(response.matches.is_empty() && response.limit_reasons.is_empty());
        assert_eq!(response.roots[0].state, SearchRootState::Partial);
    }
    fs::remove_dir_all(path).unwrap();
}
