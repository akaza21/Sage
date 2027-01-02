//! Acyclic subtree-walk and snapshot-commit helpers for `path_index::patch` (`#1406`).

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

use crate::{
    RootIdentity,
    dir_cache::{self, RootCacheKey, is_sage_atomic_temp_name},
    directory_skip::skip_workspace_directory_name,
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
    path_glob::PathGlobs,
    search::types::MAX_SEARCH_DEPTH,
};

use super::{
    arena::{MAX_INDEXED_PATH_BYTES, PathArena},
    build::{Walk, WalkCache},
    cache::{IndexedRoot, ProjectIndex, free_on_walker, invalidate_project_slot, lock_index},
};

pub(super) struct SubtreeWalkArgs<'a> {
    pub(super) snapshot: &'a ProjectIndex,
    pub(super) cache_key: &'a RootCacheKey,
    pub(super) root_path: &'a Path,
    pub(super) root_identity: RootIdentity,
    pub(super) ignore_gen: u64,
    pub(super) rules: &'a IgnoreRules,
    pub(super) excluded: &'a PathGlobs,
    pub(super) root_limit: usize,
    pub(super) stop: &'a AtomicBool,
}

pub(super) fn walk_subtree_into(
    args: &SubtreeWalkArgs<'_>,
    dir: &str,
    new_arena: &mut PathArena,
) -> Option<(usize, usize)> {
    if !ancestors_admitted(args.root_path, dir, args.excluded) || args.excluded.matches(dir) {
        return Some((0, 0));
    }
    let depth = dir.split('/').count();
    if depth > MAX_SEARCH_DEPTH {
        return Some((0, 0));
    }
    let parent = parent_rel(dir);
    let (_, parent_chain, parent_ignored, _) = dir_cache::shared().chain_for(
        args.cache_key,
        args.root_path,
        args.root_identity,
        parent,
        None,
        args.snapshot.inputs.use_ignore_files,
        args.snapshot.inputs.global_excludes.as_deref(),
        false,
    );
    if parent_ignored || args.rules.is_ignored(&parent_chain, dir, true) {
        return Some((0, 0));
    }
    let room = args.root_limit.saturating_sub(new_arena.len());
    let walked = Walk {
        rules: args.rules,
        excluded: args.excluded,
        stop: args.stop,
        room,
        expect: (0, 0),
        cache: Some(WalkCache {
            cache: dir_cache::shared(),
            key: args.cache_key.clone(),
            root_identity: args.root_identity,
            ignore_gen: args.ignore_gen,
        }),
    }
    .run_subtree(args.root_path, dir, parent_chain, depth)?;
    if walked.truncated {
        return None;
    }
    let mut added = 0usize;
    for path in walked.arena.iter() {
        new_arena.push(path);
        added += 1;
    }
    Some((walked.dirs_walked, added))
}

pub(super) fn commit_patched_arena(
    snapshot: Arc<ProjectIndex>,
    root_idx: usize,
    mut new_arena: PathArena,
) -> bool {
    new_arena.trim_slack();
    let new_arena = Arc::new(new_arena);
    let roots = snapshot
        .roots
        .iter()
        .enumerate()
        .map(|(idx, root)| IndexedRoot {
            root_id: root.root_id.clone(),
            arena: if idx == root_idx {
                Arc::clone(&new_arena)
            } else {
                Arc::clone(&root.arena)
            },
            truncated: root.truncated,
        })
        .collect();
    let updated = Arc::new(ProjectIndex {
        inputs: snapshot.inputs.clone(),
        roots,
    });
    let evicted = lock_index().replace_if_same(&snapshot, Arc::clone(&updated), Instant::now());
    match evicted {
        Some(old_items) => {
            for old in old_items {
                free_on_walker(old);
            }
            true
        }
        None => {
            free_on_walker(updated);
            false
        }
    }
}

pub(super) fn snapshot_patchable_root(
    project_id: &str,
    root_id: &str,
) -> Option<(Arc<ProjectIndex>, usize)> {
    let slot = lock_index();
    if slot.has_active_walk(project_id) {
        return None;
    }
    let index = slot.find_project(project_id)?;
    let root_idx = index
        .roots
        .iter()
        .position(|root| root.root_id == root_id)?;
    if index.roots[root_idx].truncated || index.inputs.roots.get(root_idx).is_none() {
        return None;
    }
    Some((index, root_idx))
}

pub(super) fn invalidate_if_busy_or_truncated(project_id: &str, root_id: &str) -> bool {
    let needs_invalidation = {
        let slot = lock_index();
        slot.has_active_walk(project_id)
            || slot.find_project(project_id).is_some_and(|index| {
                index
                    .roots
                    .iter()
                    .find(|root| root.root_id == root_id)
                    .is_some_and(|root| root.truncated)
            })
    };
    if needs_invalidation {
        invalidate_project_slot(project_id);
        true
    } else {
        false
    }
}

pub(super) fn scan_root_shallow(
    root: &Path,
    rules: &IgnoreRules,
    excluded: &PathGlobs,
) -> std::io::Result<(Vec<String>, BTreeSet<String>)> {
    let mut raw = Vec::new();
    let mut rule_files = RuleFiles::default();
    for entry in fs::read_dir(root)?.flatten() {
        let name = entry.file_name();
        rule_files.note(&name);
        if !skip_workspace_directory_name(&name) {
            raw.push((entry, name));
        }
    }
    let chain = rules.enter(&FolderChain::default(), "", rule_files);
    let mut files = Vec::new();
    let mut dirs = BTreeSet::new();
    for (entry, name) in raw {
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.contains(['/', '\\'])
            || is_sage_atomic_temp_name(name)
            || name.len() > MAX_INDEXED_PATH_BYTES
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || excluded.matches(name) || rules.is_ignored(&chain, name, ft.is_dir())
        {
            continue;
        }
        if ft.is_dir() {
            dirs.insert(name.to_owned());
        } else if ft.is_file() {
            files.push(name.to_owned());
        }
    }
    Ok((files, dirs))
}

pub(super) fn ancestors_admitted(root: &Path, relative: &str, excluded: &PathGlobs) -> bool {
    let mut prefix = String::new();
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.len() > MAX_SEARCH_DEPTH + 1 {
        return false;
    }
    for (idx, part) in parts.iter().enumerate() {
        if skip_workspace_directory_name(OsStr::new(part)) || is_sage_atomic_temp_name(part) {
            return false;
        }
        if idx + 1 < parts.len() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if excluded.matches(&prefix) {
                return false;
            }
            let Ok(meta) = fs::symlink_metadata(root.join(&prefix)) else {
                return false;
            };
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return false;
            }
        }
    }
    true
}

pub(super) fn coalesce_dirs(dirs: &[String]) -> (bool, Vec<String>) {
    let mut has_root = false;
    let mut sub = Vec::new();
    for dir in dirs {
        if dir.is_empty() {
            has_root = true;
        } else {
            sub.push(dir.clone());
        }
    }
    sub.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    sub.dedup();
    let mut kept: Vec<String> = Vec::with_capacity(sub.len());
    for dir in sub {
        if !kept.iter().any(|parent| path_under(&dir, parent)) {
            kept.push(dir);
        }
    }
    (has_root, kept)
}

pub(super) fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_owned()
}

pub(super) fn parent_rel(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(super) fn path_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}
