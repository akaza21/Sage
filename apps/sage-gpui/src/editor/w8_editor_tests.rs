//! Black-box contract tests for Editor Search rail (S-23) and Source Control / Welcome (S-37).
//!
//! Contracts locked in:
//! 1. `group_search_hits` groups workspace search matches by file with filename-first formatting,
//!    and `find_match_byte_range` + `resolve_jump_in_document` locate exact `(line, col, range)`.
//! 2. `build_nested_folder_tree` nests child folders strictly under their parent (e.g. `dist/assets/`
//!    inside `dist/`) with accurate recursive totals and single-child path compaction.
//! 3. `welcome_modified_files` includes only tracked modified/staged/conflicted files and strictly
//!    excludes untracked build output (`dist/*`, `.zip`).

use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;

use crate::runtime::SearchHit;

use super::rail_git_tree::build_nested_folder_tree;
use super::rail_search_model::{
    SearchJumpTarget, SearchQueryOptions, find_match_byte_range, resolve_jump_in_document,
    split_file_name_and_dir,
};
use super::rail_search_results::group_search_hits;
use super::welcome_modified_files;

fn make_hit(path: &str, line: u32, preview: &str) -> SearchHit {
    SearchHit {
        resource: ResourceRef {
            root_id: "r1".into(),
            relative_path: path.into(),
        },
        line_number: line,
        column_number: 1,
        preview: preview.into(),
        preview_match: 0..preview.len(),
        fingerprint: String::new(),
    }
}

fn make_change(path: &str, index: &str, worktree: &str) -> FileChange {
    FileChange {
        resource: ResourceRef {
            root_id: "r1".into(),
            relative_path: path.into(),
        },
        original_resource: None,
        index_status: index.into(),
        worktree_status: worktree.into(),
        additions: None,
        deletions: None,
        blob_hash: None,
    }
}

#[test]
fn search_grouping_filename_first_and_jump_highlight_contract() {
    assert_eq!(
        split_file_name_and_dir("crates/sage-acp-runtime/src/adapter_pump/batch_journal.rs"),
        (
            "batch_journal.rs",
            "crates/sage-acp-runtime/src/adapter_pump"
        )
    );
    assert_eq!(split_file_name_and_dir("Cargo.toml"), ("Cargo.toml", ""));

    let hits = vec![
        make_hit(
            "crates/sage-acp-runtime/src/adapter_pump/batch_journal.rs",
            64,
            "ScopeOrShape,",
        ),
        make_hit(
            "crates/sage-acp-runtime/src/adapter_pump/batch_journal.rs",
            72,
            "Self::ScopeOrShape => \"scopeOrShape\",",
        ),
        make_hit("Cargo.toml", 5, "name = \"ScopeOrShape\""),
    ];
    let groups = group_search_hits(hits);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].file_name, "batch_journal.rs");
    assert_eq!(
        groups[0].dir_path,
        "crates/sage-acp-runtime/src/adapter_pump"
    );
    assert_eq!(groups[0].matches.len(), 2);
    assert_eq!(groups[1].file_name, "Cargo.toml");
    assert_eq!(groups[1].dir_path, "");

    let opts = SearchQueryOptions {
        query: "scopeorshape".into(),
        case_sensitive: false,
        whole_word: true,
        use_regex: false,
    };
    let line = "    Self::ScopeOrShape => \"scopeOrShape\",";
    let range = find_match_byte_range(line, &opts, 1).expect("case-insensitive whole-word match");
    assert_eq!(&line[range], "ScopeOrShape");

    let doc = "line one\n    Self::ScopeOrShape => \"scopeOrShape\",\nline three\n";
    let (line_idx, col, highlight) = resolve_jump_in_document(
        doc,
        &SearchJumpTarget {
            line: 2,
            found: Some((opts, 11)),
        },
    );
    assert_eq!((line_idx, col), (1, 10));
    assert_eq!(&doc[highlight.expect("highlight range")], "ScopeOrShape");

    let re_opts = SearchQueryOptions {
        query: "Scope\\w+".into(),
        case_sensitive: true,
        whole_word: false,
        use_regex: true,
    };
    let re_range = find_match_byte_range(line, &re_opts, 1).expect("regex match");
    assert_eq!(&line[re_range], "ScopeOrShape");
}

#[test]
fn git_nested_folder_tree_nests_dist_subfolders_strictly() {
    let mut changes = vec![
        make_change("dist/index.html", "unchanged", "untracked"),
        make_change("dist/.vite/manifest.json", "unchanged", "untracked"),
        make_change("dist/third-party/LICENSE.txt", "unchanged", "untracked"),
        make_change(
            "src-tauri/gen/schemas/capabilities.json",
            "unchanged",
            "untracked",
        ),
        make_change("sage-ui-preview-handoff.zip", "unchanged", "untracked"),
    ];
    for i in 0..12 {
        changes.push(make_change(
            &format!("dist/assets/chunk-{i:02}.js"),
            "unchanged",
            "untracked",
        ));
    }
    let refs: Vec<&FileChange> = changes.iter().collect();
    let tree = build_nested_folder_tree(&refs);

    // Top-level folders must be ONLY `dist/` and compacted `src-tauri/gen/schemas/` (no sibling `dist/assets/`).
    let top_dirs: Vec<&str> = tree.folders.iter().map(|f| f.dir.as_str()).collect();
    assert_eq!(top_dirs, vec!["dist", "src-tauri/gen/schemas"]);
    assert_eq!(tree.root_files.len(), 1);

    let dist = &tree.folders[0];
    assert_eq!(dist.total_files, 15);
    assert!(dist.default_collapsed);
    assert_eq!(dist.files.len(), 1);
    let sub_labels: Vec<&str> = dist
        .subfolders
        .iter()
        .map(|s| s.display_label.as_str())
        .collect();
    assert_eq!(sub_labels, vec![".vite/", "assets/", "third-party/"]);
    assert_eq!(dist.subfolders[1].total_files, 12);
    assert!(dist.subfolders[1].default_collapsed);
    assert_eq!(dist.all_files().len(), 15);
}

#[test]
fn editor_welcome_modified_files_excludes_untracked_build_artifacts() {
    let mut root = RootRepositoryStatus::not_repository("r1", 5);
    root.state = "repository".into();
    root.changes = vec![
        make_change("dist/index.html", "unchanged", "untracked"),
        make_change("dist/assets/app.js", "unchanged", "untracked"),
        make_change("sage-ui-preview-handoff.zip", "unchanged", "??"),
        make_change("src/lib.rs", "unchanged", "modified"),
        make_change("Cargo.toml", "modified", "unchanged"),
        make_change("README.md", "conflicted", "conflicted"),
    ];
    let roots = [root];
    let visible: Vec<&str> = welcome_modified_files(&roots, 5)
        .into_iter()
        .map(|c| c.resource.relative_path.as_str())
        .collect();
    assert_eq!(visible, vec!["src/lib.rs", "Cargo.toml", "README.md"]);
}
