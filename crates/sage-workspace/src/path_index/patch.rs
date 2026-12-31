//! Targeted `PathIndex` subtree patching and atomic-temp filtering (`#1406`).

use std::{collections::BTreeSet, fs, sync::atomic::AtomicBool};

use crate::{
    dir_cache::{
        self, InvalidationOutcome, RootCacheKey, is_ignore_or_repo_rule_path,
        is_sage_atomic_temp_path,
    },
    path_glob::PathGlobs,
    root_identity_path,
};

use super::{
    arena::{MAX_INDEXED_PATH_BYTES, PathArena},
    cache::{MAX_INDEXED_FILES, invalidate_project_slot},
    patch_helpers::{
        SubtreeWalkArgs, ancestors_admitted, coalesce_dirs, commit_patched_arena,
        invalidate_if_busy_or_truncated, normalize_rel, parent_rel, path_under, scan_root_shallow,
        snapshot_patchable_root, walk_subtree_into,
    },
};

/// Above this many dirty directories, fall back safely to full invalidation.
pub const MAX_TARGETED_PATCH_DIRS: usize = 16;

/// Result of applying a watcher-driven path or directory update to the cached `PathIndex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    /// Every reported change was a transient Sage atomic-save temporary file;
    /// the cached index stayed warm with zero filesystem reads.
    IgnoredAtomicTemp,
    /// Only the affected paths/subtrees were re-scanned and spliced into the cached index.
    Patched {
        dirs_walked: usize,
        files_removed: usize,
        files_added: usize,
    },
    /// The project has no cached `PathIndex` to patch.
    NotCached,
    /// Too many dirty dirs, truncated index, ignore/repo/symlink change, or concurrent walk:
    /// invalidated the cached project index for a safe full rebuild.
    Invalidated,
}

/// Processes watcher-reported changed paths for `(project_id, root_id)`:
/// - Ignores pure Sage atomic-save temp churn (`IgnoredAtomicTemp`).
/// - Fully invalidates `dir_cache` and `path_index` on ignore-file, `.git`,
///   symlink, or worktree changes (`Invalidated`).
/// - Otherwise patches only the affected files/subtrees in place without
///   re-walking untouched directories (`Patched`).
pub fn notify_paths_changed(
    project_id: &str,
    root_id: &str,
    changed_paths: &[String],
    has_symlink_or_worktree_change: bool,
) -> PatchOutcome {
    match dir_cache::invalidate_paths(
        project_id,
        root_id,
        changed_paths,
        has_symlink_or_worktree_change,
    ) {
        InvalidationOutcome::IgnoredAtomicTemp => return PatchOutcome::IgnoredAtomicTemp,
        InvalidationOutcome::FullRoot => {
            invalidate_project_slot(project_id);
            return PatchOutcome::Invalidated;
        }
        InvalidationOutcome::TargetedDirs(_) => {}
    }
    let real_paths: Vec<String> = changed_paths
        .iter()
        .map(|path| normalize_rel(path))
        .filter(|path| !path.is_empty() && !is_sage_atomic_temp_path(path))
        .collect();
    if real_paths.is_empty() {
        return PatchOutcome::IgnoredAtomicTemp;
    }
    if real_paths.len() > MAX_TARGETED_PATCH_DIRS {
        invalidate_project_slot(project_id);
        return PatchOutcome::Invalidated;
    }
    patch_specific_paths(project_id, root_id, &real_paths)
}

/// Patches a bounded set of dirty directories in the cached `PathIndex` without
/// re-walking untouched subtrees. Falls back safely to full invalidation when
/// `dirty_dirs` exceeds `MAX_TARGETED_PATCH_DIRS`, contains ignore-rule files,
/// or the cached index was truncated.
pub fn patch_dirty_dirs(project_id: &str, root_id: &str, dirty_dirs: &[String]) -> PatchOutcome {
    let normalized: Vec<String> = dirty_dirs.iter().map(|dir| normalize_rel(dir)).collect();
    if normalized.is_empty() {
        return PatchOutcome::NotCached;
    }
    if normalized
        .iter()
        .any(|dir| is_ignore_or_repo_rule_path(dir))
    {
        invalidate_project_slot(project_id);
        return PatchOutcome::Invalidated;
    }
    dir_cache::invalidate_dirs(project_id, root_id, &normalized);

    let (has_root, mut replace_subtrees) = coalesce_dirs(&normalized);
    if replace_subtrees.len() + usize::from(has_root) > MAX_TARGETED_PATCH_DIRS {
        invalidate_project_slot(project_id);
        return PatchOutcome::Invalidated;
    }
    let Some((snapshot, root_idx)) = snapshot_patchable_root(project_id, root_id) else {
        return if invalidate_if_busy_or_truncated(project_id, root_id) {
            PatchOutcome::Invalidated
        } else {
            PatchOutcome::NotCached
        };
    };
    let root_path = &snapshot.inputs.roots[root_idx].1;
    let Ok(root_identity) = root_identity_path(root_path) else {
        invalidate_project_slot(project_id);
        return PatchOutcome::Invalidated;
    };
    let cache_key = RootCacheKey::new(project_id, root_id);
    let (rules, ignore_gen) = dir_cache::shared().rules_for_root(
        &cache_key,
        root_path,
        root_identity,
        snapshot.inputs.use_ignore_files,
        snapshot.inputs.global_excludes.as_deref(),
    );
    let excluded = PathGlobs::new(&snapshot.inputs.files_exclude);
    let old_arena = &snapshot.roots[root_idx].arena;

    let mut new_root_direct_files: Option<Vec<String>> = None;
    let mut removed_top_dirs = BTreeSet::new();
    let mut dirs_walked = 0usize;

    if has_root {
        let Ok((direct_files, live_top_dirs)) = scan_root_shallow(root_path, &rules, &excluded)
        else {
            invalidate_project_slot(project_id);
            return PatchOutcome::Invalidated;
        };
        dirs_walked += 1;
        let old_top_dirs: BTreeSet<String> = old_arena
            .iter()
            .filter_map(|path| path.split_once('/').map(|(top, _)| top.to_owned()))
            .collect();
        for old_top in &old_top_dirs {
            if !live_top_dirs.contains(old_top) {
                removed_top_dirs.insert(old_top.clone());
            }
        }
        for live_top in live_top_dirs {
            if !old_top_dirs.contains(&live_top)
                && !replace_subtrees
                    .iter()
                    .any(|existing| existing == &live_top || path_under(&live_top, existing))
            {
                replace_subtrees.push(live_top);
            }
        }
        if replace_subtrees.len() > MAX_TARGETED_PATCH_DIRS {
            invalidate_project_slot(project_id);
            return PatchOutcome::Invalidated;
        }
        new_root_direct_files = Some(direct_files);
    }

    let mut new_arena = PathArena::with_capacity(old_arena.len(), old_arena.text_bytes());
    let mut files_removed = 0usize;
    let mut files_added = 0usize;
    for path in old_arena.iter() {
        let dropped = (has_root && !path.contains('/'))
            || (has_root
                && path
                    .split_once('/')
                    .is_some_and(|(top, _)| removed_top_dirs.contains(top)))
            || replace_subtrees
                .iter()
                .any(|dir| path == dir || path_under(path, dir));
        if dropped {
            files_removed += 1;
        } else {
            new_arena.push(path);
        }
    }
    let root_limit = MAX_INDEXED_FILES / snapshot.roots.len().max(1);
    if let Some(direct_files) = new_root_direct_files {
        for file in direct_files {
            if new_arena.len() >= root_limit {
                invalidate_project_slot(project_id);
                return PatchOutcome::Invalidated;
            }
            new_arena.push(&file);
            files_added += 1;
        }
    }
    let stop = AtomicBool::new(false);
    let args = SubtreeWalkArgs {
        snapshot: &snapshot,
        cache_key: &cache_key,
        root_path,
        root_identity,
        ignore_gen,
        rules: &rules,
        excluded: &excluded,
        root_limit,
        stop: &stop,
    };
    for dir in &replace_subtrees {
        let Some((walked_dirs, added)) = walk_subtree_into(&args, dir, &mut new_arena) else {
            invalidate_project_slot(project_id);
            return PatchOutcome::Invalidated;
        };
        dirs_walked += walked_dirs;
        files_added += added;
    }
    if commit_patched_arena(snapshot, root_idx, new_arena) {
        PatchOutcome::Patched {
            dirs_walked,
            files_removed,
            files_added,
        }
    } else {
        PatchOutcome::Invalidated
    }
}

fn patch_specific_paths(project_id: &str, root_id: &str, real_paths: &[String]) -> PatchOutcome {
    let (_, targets) = coalesce_dirs(real_paths);
    let Some((snapshot, root_idx)) = snapshot_patchable_root(project_id, root_id) else {
        return if invalidate_if_busy_or_truncated(project_id, root_id) {
            PatchOutcome::Invalidated
        } else {
            PatchOutcome::NotCached
        };
    };
    let root_path = &snapshot.inputs.roots[root_idx].1;
    let Ok(root_identity) = root_identity_path(root_path) else {
        invalidate_project_slot(project_id);
        return PatchOutcome::Invalidated;
    };
    let cache_key = RootCacheKey::new(project_id, root_id);
    let (rules, ignore_gen) = dir_cache::shared().rules_for_root(
        &cache_key,
        root_path,
        root_identity,
        snapshot.inputs.use_ignore_files,
        snapshot.inputs.global_excludes.as_deref(),
    );
    let excluded = PathGlobs::new(&snapshot.inputs.files_exclude);
    let old_arena = &snapshot.roots[root_idx].arena;
    let mut new_arena = PathArena::with_capacity(old_arena.len(), old_arena.text_bytes());
    let mut files_removed = 0usize;
    let mut files_added = 0usize;
    let mut dirs_walked = 0usize;

    for path in old_arena.iter() {
        if targets
            .iter()
            .any(|target| path == target || path_under(path, target))
        {
            files_removed += 1;
        } else {
            new_arena.push(path);
        }
    }

    let root_limit = MAX_INDEXED_FILES / snapshot.roots.len().max(1);
    let stop = AtomicBool::new(false);
    let args = SubtreeWalkArgs {
        snapshot: &snapshot,
        cache_key: &cache_key,
        root_path,
        root_identity,
        ignore_gen,
        rules: &rules,
        excluded: &excluded,
        root_limit,
        stop: &stop,
    };
    for target in &targets {
        if target.len() > MAX_INDEXED_PATH_BYTES
            || !ancestors_admitted(root_path, target, &excluded)
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(root_path.join(target)) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            if excluded.matches(target) {
                continue;
            }
            let (_, parent_chain, parent_ignored, _) = dir_cache::shared().chain_for(
                &cache_key,
                root_path,
                root_identity,
                parent_rel(target),
                None,
                snapshot.inputs.use_ignore_files,
                snapshot.inputs.global_excludes.as_deref(),
                false,
            );
            if parent_ignored || rules.is_ignored(&parent_chain, target, false) {
                continue;
            }
            if new_arena.len() >= root_limit {
                invalidate_project_slot(project_id);
                return PatchOutcome::Invalidated;
            }
            new_arena.push(target);
            files_added += 1;
        } else if meta.is_dir() {
            let Some((walked_dirs, added)) = walk_subtree_into(&args, target, &mut new_arena)
            else {
                invalidate_project_slot(project_id);
                return PatchOutcome::Invalidated;
            };
            dirs_walked += walked_dirs;
            files_added += added;
        }
    }

    if commit_patched_arena(snapshot, root_idx, new_arena) {
        PatchOutcome::Patched {
            dirs_walked,
            files_removed,
            files_added,
        }
    } else {
        PatchOutcome::Invalidated
    }
}
