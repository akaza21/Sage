//! Directory entry classification split from `search/file_prefetch.rs` (`#1407`).

use std::{
    fs::DirEntry,
    path::{Path, PathBuf},
};

use crate::{
    Workspace,
    file_walk::{WalkBufferAdmit, admit_walk_dirent, walk_buffer_remaining},
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
    path_glob::PathGlobs,
};

use super::{
    engine::SearchEngine,
    file_scan::ScanQuery,
    path_filter::CompiledFilter,
    types::{MAX_RESOURCE_PATH_BYTES, contract_join},
};

const CLASSIFY_CANCEL_CHECK_EVERY: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct WalkContext<'a> {
    pub(super) engine: &'a SearchEngine,
    pub(super) workspace: &'a Workspace,
    pub(super) rules: &'a IgnoreRules,
    pub(super) excluded: &'a PathGlobs,
    pub(super) filter: &'a CompiledFilter,
    pub(super) query: ScanQuery<'a>,
}

pub(super) struct ClassifiedFolder {
    pub(super) entries_visited: u64,
    pub(super) had_error: bool,
    pub(super) hit_entries_cap: bool,
    pub(super) subdirs: Vec<(PathBuf, String)>,
    pub(super) files: Vec<(String, String)>,
    pub(super) folder_rules: FolderChain,
}

pub(super) fn classify_directory(
    context: WalkContext<'_>,
    directory: &Path,
    relative: &str,
    parent_rules: &FolderChain,
    entries_remaining: u64,
    stopped: impl Fn() -> bool,
) -> Option<ClassifiedFolder> {
    if stopped() {
        return None;
    }
    let listed = context.engine.read_directory(directory).ok()?;
    let mut raw: Vec<DirEntry> = Vec::new();
    let mut rule_files = RuleFiles::default();
    let mut entries_visited = 0_u64;
    let mut had_error = false;
    let mut hit_entries_cap = false;

    for entry in listed {
        if stopped() {
            return None;
        }
        if entries_visited == entries_remaining {
            hit_entries_cap = true;
            break;
        }
        entries_visited += 1;
        match entry {
            Ok(entry) => {
                rule_files.note(&entry.file_name());
                match admit_walk_dirent(
                    &entry.file_name(),
                    raw.len(),
                    walk_buffer_remaining(entries_visited, entries_remaining),
                ) {
                    WalkBufferAdmit::Skip => {}
                    WalkBufferAdmit::Keep => raw.push(entry),
                    WalkBufferAdmit::Cap => {
                        hit_entries_cap = true;
                        break;
                    }
                }
            }
            Err(_) => had_error = true,
        }
    }
    if stopped() {
        return None;
    }
    raw.sort_unstable_by_key(|entry| entry.file_name());
    if hit_entries_cap {
        rule_files = RuleFiles::probe(directory);
    }
    let folder_rules = context.rules.enter(parent_rules, relative, rule_files);
    let mut subdirs = Vec::new();
    let mut files = Vec::new();
    for (idx, entry) in raw.into_iter().enumerate() {
        if idx % CLASSIFY_CANCEL_CHECK_EVERY == 0 && stopped() {
            return None;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            had_error = true;
            continue;
        };
        if name.contains(['\\', '/']) {
            had_error = true;
            continue;
        }
        let child_relative = contract_join(relative, &name);
        if child_relative.len() > MAX_RESOURCE_PATH_BYTES {
            had_error = true;
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            had_error = true;
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let is_dir = file_type.is_dir();
        if context.excluded.matches(&child_relative)
            || context
                .rules
                .is_ignored(&folder_rules, &child_relative, is_dir)
        {
            continue;
        }
        if is_dir {
            if context.filter.directory_is_admitted(&child_relative) {
                subdirs.push((entry.path(), child_relative));
            }
        } else if file_type.is_file() && context.filter.path_is_admitted(&child_relative) {
            files.push((name, child_relative));
        }
    }
    Some(ClassifiedFolder {
        entries_visited,
        had_error,
        hit_entries_cap,
        subdirs,
        files,
        folder_rules,
    })
}
