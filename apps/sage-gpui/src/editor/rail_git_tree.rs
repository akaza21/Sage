//! Pure Source Control folder-tree grouping, path filtering, and honest cap formatting.

use std::collections::{BTreeMap, HashMap};

use sage_domain::repository::{FileChange, RootRepositoryStatus};

/// Default to folder-grouped Tree view once change count exceeds this threshold.
pub const AUTO_TREE_CHANGE_THRESHOLD: usize = 15;

/// Collapse folders by default when a single directory holds at least this many changed files.
pub const AUTO_COLLAPSE_FOLDER_THRESHOLD: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScmViewMode {
    Tree,
    Flat,
}

#[derive(Debug, Clone)]
pub struct ScmFolderGroup<'a> {
    pub dir: String,
    pub display_label: String,
    pub files: Vec<&'a FileChange>,
    pub default_collapsed: bool,
}

#[derive(Debug, Clone)]
pub struct ScmTreePartition<'a> {
    pub folders: Vec<ScmFolderGroup<'a>>,
    pub root_files: Vec<&'a FileChange>,
}

/// Parent directory of a repo-relative path without trailing slash (empty for root files).
pub fn parent_dir_of(relative_path: &str) -> &str {
    relative_path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Returns `true` when at least one non-root directory contains two or more changed files.
pub fn has_grouped_folders(changes: &[&FileChange]) -> bool {
    let mut dir_counts: HashMap<&str, usize> = HashMap::new();
    for ch in changes {
        let dir = parent_dir_of(&ch.resource.relative_path);
        if dir.is_empty() {
            continue;
        }
        let count = dir_counts.entry(dir).or_insert(0);
        *count += 1;
        if *count >= 2 {
            return true;
        }
    }
    false
}

/// Resolves active SCM list mode: explicit user override, or Tree when >15 changes or grouped folders exist.
pub fn resolve_scm_view_mode(
    override_mode: Option<ScmViewMode>,
    changes: &[&FileChange],
) -> ScmViewMode {
    if let Some(mode) = override_mode {
        return mode;
    }
    if changes.len() > AUTO_TREE_CHANGE_THRESHOLD || has_grouped_folders(changes) {
        ScmViewMode::Tree
    } else {
        ScmViewMode::Flat
    }
}

/// Case-insensitive path filter supporting whitespace-separated AND tokens.
pub fn change_matches_filter(change: &FileChange, query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let path_lower = change.resource.relative_path.to_lowercase();
    trimmed
        .split_whitespace()
        .all(|token| path_lower.contains(&token.to_lowercase()))
}

pub fn filter_change_refs<'a>(changes: &[&'a FileChange], query: &str) -> Vec<&'a FileChange> {
    if query.trim().is_empty() {
        return changes.to_vec();
    }
    changes
        .iter()
        .copied()
        .filter(|ch| change_matches_filter(ch, query))
        .collect()
}

/// Groups a change slice into deterministic sorted folder buckets plus root-level files.
pub fn build_folder_groups<'a>(entries: &[&'a FileChange]) -> ScmTreePartition<'a> {
    let mut by_dir: BTreeMap<&str, Vec<&'a FileChange>> = BTreeMap::new();
    let mut root_files = Vec::new();
    for &ch in entries {
        let dir = parent_dir_of(&ch.resource.relative_path);
        if dir.is_empty() {
            root_files.push(ch);
        } else {
            by_dir.entry(dir).or_default().push(ch);
        }
    }
    let folders = by_dir
        .into_iter()
        .map(|(dir, files)| {
            let default_collapsed = files.len() >= AUTO_COLLAPSE_FOLDER_THRESHOLD;
            ScmFolderGroup {
                dir: dir.to_owned(),
                display_label: format!("{dir}/"),
                files,
                default_collapsed,
            }
        })
        .collect();
    ScmTreePartition {
        folders,
        root_files,
    }
}

/// Resolves whether a folder row should render collapsed. Active filters always auto-expand matches.
pub fn effective_folder_collapsed(
    default_collapsed: bool,
    explicit_override: Option<bool>,
    filter_active: bool,
) -> bool {
    if filter_active {
        false
    } else {
        explicit_override.unwrap_or(default_collapsed)
    }
}

pub fn is_root_truncated(root: &RootRepositoryStatus) -> bool {
    root.truncated || root.changes_overflowed
}

pub fn format_capped_count(count: usize, cap: usize, truncated: bool) -> String {
    let shown = count.min(cap);
    if truncated || count > cap {
        format!("{shown}+")
    } else {
        shown.to_string()
    }
}

pub fn format_scm_header_title(
    roots: &[RootRepositoryStatus],
    project_truncated: bool,
    cap: usize,
) -> String {
    let total: usize = roots.iter().map(|r| r.changes.len()).sum();
    let truncated = project_truncated || total > cap || roots.iter().any(is_root_truncated);
    format!(
        "SOURCE CONTROL ({})",
        format_capped_count(total, cap, truncated)
    )
}

/// Determines which change group carries the `+` truncation suffix for a truncated root.
pub fn truncated_group_flags(
    root_truncated: bool,
    conflicts_len: usize,
    staged_len: usize,
    unstaged_len: usize,
    untracked_len: usize,
) -> (bool, bool, bool, bool) {
    if !root_truncated {
        return (false, false, false, false);
    }
    if untracked_len > 0 {
        (false, false, false, true)
    } else if unstaged_len > 0 {
        (false, false, true, false)
    } else if staged_len > 0 {
        (false, true, false, false)
    } else if conflicts_len > 0 {
        (true, false, false, false)
    } else {
        (false, false, false, false)
    }
}

pub fn format_group_count(
    visible_len: usize,
    total_len: usize,
    truncated: bool,
    filter_active: bool,
) -> String {
    let total_str = if truncated {
        format!("{total_len}+")
    } else {
        total_len.to_string()
    };
    if filter_active && visible_len != total_len {
        format!("{visible_len} / {total_str}")
    } else {
        total_str
    }
}

pub fn format_branch_changed_label(count: usize, cap: usize, truncated: bool) -> String {
    format!("{} changed", format_capped_count(count, cap, truncated))
}

pub fn format_right_pane_changes_count(count: usize, cap: usize, truncated: bool) -> String {
    format!("({})", format_capped_count(count, cap, truncated))
}

pub fn truncated_cap_banner_text(cap: usize) -> String {
    format!("Showing first {cap} changes · collapse folders or filter")
}
