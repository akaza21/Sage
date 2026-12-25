use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

use sage_core::error::AppError;
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::{
    Workspace,
    search::{
        SearchControl, WorkspaceSearchOptions,
        replace::{ReplaceSpec, Replacer},
        search_workspaces,
    },
};

#[test]
fn single_line_replace_enforces_max_bytes_and_find_cancels_cleanly() {
    let spec = ReplaceSpec {
        query: "a".into(),
        replacement: "bb".into(),
        case_sensitive: false,
        whole_word: false,
        use_regex: false,
        preserve_case: false,
    };
    let replacer = Replacer::keeping_spaces(&spec).unwrap();
    let single_line = "a".repeat(200_000);
    let err = replacer.replace(&single_line, None, 1024).unwrap_err();
    assert!(matches!(err, AppError::ResourceLimit(_)));

    let cancel = AtomicBool::new(true);
    assert!(
        replacer
            .matches_cancellable(&single_line, 5_000, &cancel)
            .is_none()
    );

    let active = AtomicBool::new(false);
    let mut ranges = Vec::new();
    let completed = replacer.push_line_matches(&single_line, 0, 50, &active, &mut ranges);
    assert!(completed);
    assert_eq!(ranges.len(), 50);

    active.store(true, Ordering::Relaxed);
    assert!(!replacer.push_line_matches(&single_line, 0, 100, &active, &mut ranges));
}

#[test]
fn crlf_end_anchor_regex_and_newline_query_rejection_are_consistent() {
    let root = TestTempDir::new("sage-regex-crlf");
    fs::write(root.join("crlf.txt"), "alpha\r\nbeta_end\r\n").unwrap();
    let ws = Workspace::open("p", "r", &root).unwrap();
    let opts = WorkspaceSearchOptions {
        use_regex: true,
        ..Default::default()
    };
    let (hits, truncated) = search_workspaces(
        std::slice::from_ref(&ws),
        r"alpha$",
        &opts,
        &SearchControl::default(),
    )
    .unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line_number, 1);

    let bad = search_workspaces(&[ws], "alpha\nbeta", &opts, &SearchControl::default());
    assert!(matches!(bad, Err(AppError::InvalidRequest(_))));
}
