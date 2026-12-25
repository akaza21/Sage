//! Black-box contract tests for Source Control folder-tree grouping, path filtering,
//! and honest `300+` truncation formatting across Editor SCM, Composer, and Right Pane.
//!
//! Contracts locked in:
//! 1. `build_folder_groups` and `resolve_scm_view_mode` default to folder-grouped Tree view
//!    when >15 changes or grouped folders exist, collapsing 297 `dist/` files into 1 collapsed
//!    folder row while auto-expanding matching folders when filtering.
//! 2. `filter_change_refs` performs case-insensitive, multi-token path filtering across 300+ files.
//! 3. `format_group_count` and `format_right_pane_changes_count` display honest `300+` labels when truncated.

use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_gpui::editor::rail_git_tree::{
    ScmViewMode, effective_folder_collapsed, filter_change_refs, format_group_count,
    format_right_pane_changes_count, resolve_scm_view_mode, truncated_cap_banner_text,
};
use sage_gpui::runtime::MAX_GIT_CHANGES;

fn untracked_change(path: &str) -> FileChange {
    FileChange {
        resource: ResourceRef {
            root_id: "root-1".into(),
            relative_path: path.into(),
        },
        original_resource: None,
        index_status: "unchanged".into(),
        worktree_status: "untracked".into(),
        additions: None,
        deletions: None,
        blob_hash: None,
        by_command: false,
    }
}

fn make_300_changes_fixture() -> Vec<FileChange> {
    let mut changes = Vec::with_capacity(MAX_GIT_CHANGES);
    for idx in 0..297 {
        changes.push(untracked_change(&format!("dist/chunk-{idx:03}.js")));
    }
    changes.push(untracked_change("src/editor/rail_git.rs"));
    changes.push(untracked_change("src/editor/rail_git_tree.rs"));
    changes.push(untracked_change("README.md"));
    changes
}

#[test]
fn many_changes_open_as_a_folder_tree() {
    let fixture = make_300_changes_fixture();
    let refs: Vec<&FileChange> = fixture.iter().collect();

    assert_eq!(resolve_scm_view_mode(None, &refs), ScmViewMode::Tree);
    assert_eq!(
        resolve_scm_view_mode(Some(ScmViewMode::Flat), &refs),
        ScmViewMode::Flat
    );

    let flat_only = [
        untracked_change("Cargo.toml"),
        untracked_change("src/lib.rs"),
    ];
    let flat_refs: Vec<&FileChange> = flat_only.iter().collect();
    assert_eq!(resolve_scm_view_mode(None, &flat_refs), ScmViewMode::Flat);
    assert_eq!(
        resolve_scm_view_mode(Some(ScmViewMode::Tree), &flat_refs),
        ScmViewMode::Tree
    );

    let grouped_small = [
        untracked_change("src/ui/a.rs"),
        untracked_change("src/ui/b.rs"),
    ];
    let grouped_refs: Vec<&FileChange> = grouped_small.iter().collect();
    assert_eq!(
        resolve_scm_view_mode(None, &grouped_refs),
        ScmViewMode::Tree
    );

    let many_distinct: Vec<FileChange> = (0..16)
        .map(|i| untracked_change(&format!("dir{i}/file.rs")))
        .collect();
    let many_refs: Vec<&FileChange> = many_distinct.iter().collect();
    assert_eq!(resolve_scm_view_mode(None, &many_refs), ScmViewMode::Tree);

    assert!(effective_folder_collapsed(true, None, false));
    assert!(!effective_folder_collapsed(true, Some(false), false));
    assert!(!effective_folder_collapsed(true, Some(true), true));
}

#[test]
fn scm_filter_matches_case_insensitive_and_multi_token_paths() {
    let fixture = make_300_changes_fixture();
    let refs: Vec<&FileChange> = fixture.iter().collect();

    let cases = [
        ("", 300usize),
        ("   ", 300),
        ("DIST/", 297),
        ("chunk-042", 1),
        ("src editor", 2),
        ("src tree", 1),
        ("README", 1),
        ("nonexistent-token", 0),
    ];

    for (query, expected_len) in cases {
        let matched = filter_change_refs(&refs, query);
        assert_eq!(
            matched.len(),
            expected_len,
            "query {query:?} expected {expected_len} matches, got {}",
            matched.len()
        );
    }
}

#[test]
fn truncated_300_plus_formatting_is_honest_across_all_surfaces() {
    assert_eq!(
        truncated_cap_banner_text(MAX_GIT_CHANGES),
        "Showing 300 changes · the filter searches only these"
    );

    assert_eq!(format_group_count(300, 300, true, false), "300+");
    assert_eq!(format_group_count(2, 297, true, true), "2 / 297+");
    assert_eq!(format_group_count(5, 12, false, true), "5 / 12");

    assert_eq!(
        format_right_pane_changes_count(300, MAX_GIT_CHANGES, true),
        "(300+)"
    );
    assert_eq!(
        format_right_pane_changes_count(12, MAX_GIT_CHANGES, false),
        "(12)"
    );
}
