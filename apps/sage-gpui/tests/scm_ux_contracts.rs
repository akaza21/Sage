//! Black-box contract tests for Source Control folder-tree grouping, path filtering,
//! and honest `300+` truncation formatting across Editor SCM, Composer, and Right Pane.
//!
//! Contracts locked in:
//! 1. `build_folder_groups` and `resolve_scm_view_mode` default to folder-grouped Tree view
//!    when >15 changes or grouped folders exist, collapsing 297 `dist/` files into 1 collapsed
//!    folder row while auto-expanding matching folders when filtering.
//! 2. `filter_change_refs` performs case-insensitive, multi-token path filtering across 300+ files.
//! 3. `format_scm_header_title`, `format_group_count`, `format_branch_changed_label`, and
//!    `format_right_pane_changes_count` display honest `300+` labels when truncated.

use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;
use sage_gpui::editor::rail_git_tree::{
    ScmViewMode, build_folder_groups, effective_folder_collapsed, filter_change_refs,
    format_branch_changed_label, format_group_count, format_right_pane_changes_count,
    format_scm_header_title, resolve_scm_view_mode, truncated_cap_banner_text,
    truncated_group_flags,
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
    }
}

fn make_root(changes: Vec<FileChange>, truncated: bool, overflowed: bool) -> RootRepositoryStatus {
    let mut root = RootRepositoryStatus::not_repository("root-1", 5);
    root.state = "repository".into();
    root.branch = Some("main".into());
    root.changes = changes;
    root.truncated = truncated;
    root.changes_overflowed = overflowed;
    root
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
fn folder_tree_groups_300_untracked_files_and_resolves_view_mode() {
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

    let tree = build_folder_groups(&refs);
    assert_eq!(tree.folders.len(), 2);
    assert_eq!(tree.root_files.len(), 1);
    assert_eq!(tree.root_files[0].resource.relative_path, "README.md");

    let dist = &tree.folders[0];
    assert_eq!(dist.dir, "dist");
    assert_eq!(dist.display_label, "dist/");
    assert_eq!(dist.files.len(), 297);
    assert!(dist.default_collapsed);
    assert!(effective_folder_collapsed(
        dist.default_collapsed,
        None,
        false
    ));
    assert!(!effective_folder_collapsed(
        dist.default_collapsed,
        Some(false),
        false
    ));
    assert!(!effective_folder_collapsed(
        dist.default_collapsed,
        Some(true),
        true
    ));

    let editor = &tree.folders[1];
    assert_eq!(editor.dir, "src/editor");
    assert_eq!(editor.display_label, "src/editor/");
    assert_eq!(editor.files.len(), 2);
    assert!(!editor.default_collapsed);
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
    let fixture = make_300_changes_fixture();
    let trunc_root = make_root(fixture.clone(), true, false);
    let exact_root = make_root(fixture[..12].to_vec(), false, false);

    assert_eq!(
        format_scm_header_title(std::slice::from_ref(&trunc_root), false, MAX_GIT_CHANGES),
        "SOURCE CONTROL (300+)"
    );
    assert_eq!(
        format_scm_header_title(std::slice::from_ref(&exact_root), false, MAX_GIT_CHANGES),
        "SOURCE CONTROL (12)"
    );
    assert_eq!(
        truncated_cap_banner_text(MAX_GIT_CHANGES),
        "Showing first 300 changes · collapse folders or filter"
    );

    assert_eq!(
        truncated_group_flags(true, 0, 0, 0, 300),
        (false, false, false, true)
    );
    assert_eq!(
        truncated_group_flags(true, 0, 2, 10, 0),
        (false, false, true, false)
    );
    assert_eq!(
        truncated_group_flags(false, 0, 2, 10, 20),
        (false, false, false, false)
    );

    assert_eq!(format_group_count(300, 300, true, false), "300+");
    assert_eq!(format_group_count(2, 297, true, true), "2 / 297+");
    assert_eq!(format_group_count(5, 12, false, true), "5 / 12");

    assert_eq!(
        format_branch_changed_label(300, MAX_GIT_CHANGES, true),
        "300+ changed"
    );
    assert_eq!(
        format_branch_changed_label(4, MAX_GIT_CHANGES, false),
        "4 changed"
    );

    assert_eq!(
        format_right_pane_changes_count(300, MAX_GIT_CHANGES, true),
        "(300+)"
    );
    assert_eq!(
        format_right_pane_changes_count(12, MAX_GIT_CHANGES, false),
        "(12)"
    );
}
