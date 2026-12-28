use std::fs;

use sage_core::error::{AppError, AppResult};
use sage_test_support::temp_dir::TestTempDir as TempDir;
use sage_workspace::{
    Workspace,
    search::{
        SearchControl, WorkspaceSearchMatch, WorkspaceSearchOptions,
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
    "docs/guide.md",
    "src/lib.rs",
    "src/nested/mod.rs",
    "tests/e2e.rs",
    "tmp/out.rs",
];

fn fixture() -> TempDir {
    let dir = TempDir::new("sage-search-filters");
    for path in FIXTURE {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "let needle = 1; // needle\n").unwrap();
    }
    fs::write(dir.path().join(".gitignore"), "tmp/\n").unwrap();
    dir
}

fn search(
    dir: &TempDir,
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
    let workspace = Workspace::open("project-filters", "root-1", dir.path()).unwrap();
    search_workspaces(&[workspace], query, options, control)
}

#[test]
fn include_exclude_fields_and_ignore_toggle_select_searched_files() {
    let dir = fixture();
    let main = "apps/web/main.rs";
    let panel = "apps/web/src/search/panel.rs";
    let unit = "apps/web/tests/unit.rs";
    let tracked = &FIXTURE[..8];
    let cases: &[(&str, &str, bool, &[&str])] = &[
        ("", "", false, tracked),
        ("", "", true, FIXTURE),
        ("tmp", "", false, &[]),
        ("tmp", "", true, &["tmp/out.rs"]),
        ("apps/**", "", false, &[main, panel, unit]),
        ("apps", "tests", false, &[main, panel]),
        ("apps/**", "tests/**", false, &[main, panel]),
        ("*.md, !apps/**", "", false, &["docs/guide.md"]),
        ("./crates/**", "", false, &["crates/core/lib.rs"]),
        ("apps/**/search/*.rs", "", false, &[panel]),
        ("./apps/*/src/**", "", false, &[panel]),
        ("./src/*.rs", "", false, &["src/lib.rs"]),
        ("", "./tests/**", false, &tracked[..7]),
        ("", "*.rs, docs/none", false, &["docs/guide.md"]),
    ];
    for (include, exclude, include_ignored, expected) in cases {
        let case = format!("include={include:?} exclude={exclude:?} ignored={include_ignored}");
        let (include_patterns, exclude_patterns) = search_globs(include, exclude);
        let options = WorkspaceSearchOptions {
            include_patterns,
            exclude_patterns,
            include_ignored: *include_ignored,
            ..Default::default()
        };
        let (hits, truncated) = search(&dir, "needle", &options, &SearchControl::default())
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        let mut paths: Vec<_> = hits
            .into_iter()
            .map(|hit| hit.resource.relative_path)
            .collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths, *expected, "{case}");
        assert!(!truncated, "{case}");
    }
}

#[test]
fn results_cap_with_live_count_and_cancelled_search_returns_nothing() {
    let dir = fixture();
    let many = "overflow-needle\n".repeat(MAX_SEARCH_RESULTS + 10);
    fs::write(dir.path().join("docs/many.txt"), many).unwrap();
    let control = SearchControl::default();
    let options = WorkspaceSearchOptions::default();
    let (hits, truncated) = search(&dir, "overflow-needle", &options, &control).unwrap();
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
    let query = r"foo=(\d+);y+end$";
    let options = WorkspaceSearchOptions {
        use_regex: true,
        ..Default::default()
    };
    let (hits, _) = search(&dir, query, &options, &SearchControl::default()).unwrap();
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

#[test]
fn utf16_and_western_files_are_searched_and_binary_ones_are_not() {
    let dir = TempDir::new("sage-search-encodings");
    let utf16 = |text: &str| -> Vec<u8> {
        let units = text.encode_utf16().flat_map(u16::to_le_bytes);
        [0xff, 0xfe].into_iter().chain(units).collect()
    };
    fs::write(
        dir.path().join("utf16.txt"),
        utf16("one\r\n\u{e9}t\u{e9} needle\r\n"),
    )
    .unwrap();
    fs::write(
        dir.path().join("western.txt"),
        b"one\r\n\xe9t\xe9 needle\r\n",
    )
    .unwrap();
    fs::write(dir.path().join("binary.bin"), b"needle\0\xff").unwrap();
    fs::write(dir.path().join("utf16.bin"), b"\xff\xfe\0\0needle").unwrap();

    let options = WorkspaceSearchOptions::default();
    let (found, truncated) = search(&dir, "needle", &options, &SearchControl::default()).unwrap();
    assert!(!truncated);
    let places = found.iter().map(|found| {
        let path = &*found.resource.relative_path;
        assert_eq!(found.preview, "\u{e9}t\u{e9} needle");
        let bytes = fs::read(dir.path().join(path)).unwrap();
        assert_eq!(
            found.fingerprint,
            sage_workspace::content_fingerprint(&bytes)
        );
        (path, found.line_number, found.column_number)
    });
    let expected = [("utf16.txt", 2, 5), ("western.txt", 2, 5)];
    assert_eq!(places.collect::<Vec<_>>(), expected);
}
