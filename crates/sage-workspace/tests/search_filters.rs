//! Editor Search contracts through the real `search_workspaces` engine (no mocks):
//! 1. The `files to include` / `files to exclude` fields and the "Use exclude settings and
//!    ignore files" toggle decide which files are searched; globs match at any depth unless
//!    `./` anchors them to the root (VS Code semantics).
//! 2. Results cap at `MAX_SEARCH_RESULTS` with `truncated`, and the control's live count
//!    reaches the cap.
//! 3. A cancelled search returns no hits.

use std::fs;

use sage_core::error::AppError;
use sage_test_support::temp_dir::TestTempDir as TempDir;
use sage_workspace::{
    Workspace,
    search::{
        SearchControl, WorkspaceSearchOptions,
        replace::{ReplaceSpec, Replacer},
        search_globs, search_workspaces,
        types::MAX_SEARCH_RESULTS,
    },
};

const FIXTURE: &[&str] = &[
    "apps/web/main.rs",
    "apps/web/src/search/panel.rs",
    "apps/web/tests/unit.rs",
    "crates/core/lib.rs",
    "src/lib.rs",
    "src/nested/mod.rs",
    "tests/e2e.rs",
    "docs/guide.md",
    "build/out.rs",
];

fn fixture() -> TempDir {
    let dir = TempDir::new("sage-search-filters");
    for path in FIXTURE {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "let needle = 1; // needle\n").unwrap();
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
    paths.sort();
    Ok((paths, truncated))
}

#[test]
fn include_exclude_fields_and_ignore_toggle_select_searched_files() {
    let dir = fixture();
    let all_tracked = [
        "apps/web/main.rs",
        "apps/web/src/search/panel.rs",
        "apps/web/tests/unit.rs",
        "crates/core/lib.rs",
        "docs/guide.md",
        "src/lib.rs",
        "src/nested/mod.rs",
        "tests/e2e.rs",
    ];
    let cases: &[(&str, &str, bool, &[&str])] = &[
        ("", "", true, &all_tracked),
        (
            "apps/**",
            "",
            true,
            &[
                "apps/web/main.rs",
                "apps/web/src/search/panel.rs",
                "apps/web/tests/unit.rs",
            ],
        ),
        (
            "apps",
            "tests",
            true,
            &["apps/web/main.rs", "apps/web/src/search/panel.rs"],
        ),
        (
            "*.rs, !tests/**",
            "",
            true,
            &[
                "apps/web/main.rs",
                "apps/web/src/search/panel.rs",
                "crates/core/lib.rs",
                "src/lib.rs",
                "src/nested/mod.rs",
            ],
        ),
        (
            "apps/**",
            "tests/**",
            true,
            &["apps/web/main.rs", "apps/web/src/search/panel.rs"],
        ),
        ("./crates/**", "", true, &["crates/core/lib.rs"]),
        (
            "apps/**/search/*.rs",
            "",
            true,
            &["apps/web/src/search/panel.rs"],
        ),
        (
            "./apps/*/src/**",
            "",
            true,
            &["apps/web/src/search/panel.rs"],
        ),
        (
            "./apps/**/panel.rs",
            "",
            true,
            &["apps/web/src/search/panel.rs"],
        ),
        ("./src/*.rs", "", true, &["src/lib.rs"]),
        (
            "",
            "./tests/**",
            true,
            &[
                "apps/web/main.rs",
                "apps/web/src/search/panel.rs",
                "apps/web/tests/unit.rs",
                "crates/core/lib.rs",
                "docs/guide.md",
                "src/lib.rs",
                "src/nested/mod.rs",
            ],
        ),
        (
            "",
            "*.md, apps/web/main.rs",
            true,
            &[
                "apps/web/src/search/panel.rs",
                "apps/web/tests/unit.rs",
                "crates/core/lib.rs",
                "src/lib.rs",
                "src/nested/mod.rs",
                "tests/e2e.rs",
            ],
        ),
        (
            "",
            "",
            false,
            &[
                "apps/web/main.rs",
                "apps/web/src/search/panel.rs",
                "apps/web/tests/unit.rs",
                "build/out.rs",
                "crates/core/lib.rs",
                "docs/guide.md",
                "src/lib.rs",
                "src/nested/mod.rs",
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
        let (mut paths, truncated) = search(&dir, "needle", &options, &SearchControl::default())
            .unwrap_or_else(|e| panic!("include={include:?} exclude={exclude:?}: {e}"));
        paths.dedup();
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
    assert!(matches!(
        search(&dir, "needle", &options, &cancelled),
        Err(AppError::TaskInterrupted(_))
    ));
}

#[test]
fn a_shortened_line_never_previews_a_replacement_that_would_not_be_written() {
    let dir = TempDir::new("sage-search-preview");
    let long = format!("foo=12;{}end\n", "y".repeat(400));
    fs::write(dir.path().join("a.txt"), format!("foo=12;yend\n{long}")).unwrap();
    let workspace = Workspace::open("project-filters", "root-1", dir.path()).unwrap();
    let query = r"foo=(\d+);y+end$";
    let options = WorkspaceSearchOptions {
        use_regex: true,
        ..Default::default()
    };
    let control = SearchControl::default();
    let (hits, _) = search_workspaces(
        "project-filters",
        vec![workspace],
        query,
        &options,
        &control,
    )
    .unwrap();
    let replacer = Replacer::new(&ReplaceSpec {
        query: query.into(),
        replacement: "[$1]".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
        preserve_case: false,
    })
    .unwrap();
    let previews = hits.iter().map(|hit| {
        replacer
            .replacement_at(&hit.preview, &hit.preview_match)
            .ok()
    });
    assert_eq!(previews.collect::<Vec<_>>(), [Some("[12]".into()), None]);
}
