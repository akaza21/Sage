//! Editor Search contracts through the real `search_workspaces` engine (no mocks):
//! 1. The `files to include` / `files to exclude` fields and the "Use exclude settings and
//!    ignore files" toggle decide which files are searched; globs match at any depth unless
//!    `./` anchors them to the root (VS Code semantics).
//! 2. Results cap at `MAX_SEARCH_RESULTS` with `truncated`, and the control's live count
//!    reaches the cap.
//! 3. A cancelled search returns no hits.

use std::fs;

use sage_test_support::temp_dir::TestTempDir as TempDir;
use sage_workspace::{
    Workspace,
    search::{
        SearchControl, WorkspaceSearchOptions, search_globs, search_workspaces,
        types::MAX_SEARCH_RESULTS,
    },
};

const FIXTURE: &[&str] = &[
    "apps/web/main.rs",
    "apps/web/tests/unit.rs",
    "tests/e2e.rs",
    "docs/guide.md",
    "build/out.rs",
];

fn fixture() -> TempDir {
    let dir = TempDir::new("sage-search-filters");
    for path in FIXTURE {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "let needle = 1;\n").unwrap();
    }
    fs::write(dir.path().join(".gitignore"), "build/\n").unwrap();
    dir
}

fn search(
    dir: &TempDir,
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
) -> sage_core::error::AppResult<(Vec<String>, bool)> {
    let workspace = Workspace::open("project-filters", "root-1", dir.path()).unwrap();
    let (hits, truncated) =
        search_workspaces("project-filters", vec![workspace], query, options, control)?;
    let mut paths: Vec<String> = hits.into_iter().map(|h| h.resource.relative_path).collect();
    paths.dedup();
    paths.sort();
    Ok((paths, truncated))
}

#[test]
fn include_exclude_fields_and_ignore_toggle_select_searched_files() {
    let dir = fixture();
    let all_tracked = [
        "apps/web/main.rs",
        "apps/web/tests/unit.rs",
        "docs/guide.md",
        "tests/e2e.rs",
    ];
    let cases: &[(&str, &str, bool, &[&str])] = &[
        ("", "", true, &all_tracked),
        (
            "apps/**",
            "",
            true,
            &["apps/web/main.rs", "apps/web/tests/unit.rs"],
        ),
        ("apps", "tests", true, &["apps/web/main.rs"]),
        ("*.rs, !tests/**", "", true, &["apps/web/main.rs"]),
        ("apps/**", "tests/**", true, &["apps/web/main.rs"]),
        (
            "",
            "./tests/**",
            true,
            &[
                "apps/web/main.rs",
                "apps/web/tests/unit.rs",
                "docs/guide.md",
            ],
        ),
        (
            "",
            "*.md, apps/web/main.rs",
            true,
            &["apps/web/tests/unit.rs", "tests/e2e.rs"],
        ),
        (
            "",
            "",
            false,
            &[
                "apps/web/main.rs",
                "apps/web/tests/unit.rs",
                "build/out.rs",
                "docs/guide.md",
                "tests/e2e.rs",
            ],
        ),
        ("build", "", false, &["build/out.rs"]),
        ("build", "", true, &[]),
    ];
    for (include, exclude, use_exclude_settings, expected) in cases {
        let (include_patterns, exclude_patterns) = search_globs(include, exclude);
        let options = WorkspaceSearchOptions {
            include_patterns,
            exclude_patterns,
            include_ignored: !use_exclude_settings,
            ..Default::default()
        };
        let (paths, truncated) = search(&dir, "needle", &options, &SearchControl::default())
            .unwrap_or_else(|e| panic!("include={include:?} exclude={exclude:?}: {e}"));
        assert_eq!(
            paths, *expected,
            "include={include:?} exclude={exclude:?} excludes={use_exclude_settings}"
        );
        assert!(!truncated);
    }
}

#[test]
fn results_cap_with_live_count_and_cancelled_search_returns_nothing() {
    let dir = fixture();
    let many = "overflow-needle\n".repeat(MAX_SEARCH_RESULTS + 10);
    fs::write(dir.path().join("docs/many.txt"), many).unwrap();
    let workspace = Workspace::open("project-filters", "root-1", dir.path()).unwrap();
    let control = SearchControl::default();
    let options = WorkspaceSearchOptions::default();
    let (hits, truncated) = search_workspaces(
        "project-filters",
        vec![workspace],
        "overflow-needle",
        &options,
        &control,
    )
    .unwrap();
    assert_eq!(hits.len(), MAX_SEARCH_RESULTS);
    assert!(truncated);
    assert_eq!(control.matches_found(), MAX_SEARCH_RESULTS);

    let cancelled = SearchControl::default();
    cancelled.cancel();
    assert!(search(&dir, "needle", &options, &cancelled).is_err());
}
