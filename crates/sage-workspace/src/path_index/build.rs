//! The walk is breadth first, so a truncated walk keeps the shallower Files.
//!
//! The walk runs on one thread. Four threads walked 200k Files in 0.08 s
//! instead of 0.2 s, but glibc gives each thread its own memory pool and
//! keeps what a walk freed there, so the process stayed 50 to 150 MiB larger
//! afterwards; on one thread it returns to where it started.

use std::{
    collections::VecDeque,
    ffi::OsString,
    fs::{self, DirEntry},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    RootIdentity,
    dir_cache::{DirCache, MAX_CACHED_CHAINS_PER_ROOT, RootCacheKey, is_sage_atomic_temp_name},
    directory_skip::skip_workspace_directory_name,
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
    path_glob::PathGlobs,
    search::types::MAX_SEARCH_DEPTH,
};

use super::arena::{MAX_INDEXED_PATH_BYTES, PathArena};

/// A walk stops, marked truncated, after entering this many folders, so a
/// tree of empty folders can't grow the stack without bound.
const MAX_WALK_FOLDERS: usize = 100_000;
const FOLDER_ENTRY_SLACK: usize = 256;
const MAX_FOLDER_BUFFERED_ENTRIES: usize = 16_384;
const MAX_RETAINED_ENTRIES_CAPACITY: usize = 4_096;

struct Folder {
    path: PathBuf,
    relative: String,
    chain: FolderChain,
    depth: usize,
}

pub(super) struct Walked {
    pub(super) arena: PathArena,
    pub(super) truncated: bool,
    pub(super) dirs_walked: usize,
}

pub(super) struct WalkCache<'a> {
    pub(super) cache: &'a DirCache,
    pub(super) key: RootCacheKey,
    pub(super) root_identity: RootIdentity,
    pub(super) ignore_gen: u64,
}

pub(super) struct Walk<'a> {
    pub(super) rules: &'a IgnoreRules,
    pub(super) excluded: &'a PathGlobs,
    pub(super) stop: &'a AtomicBool,
    pub(super) room: usize,
    /// Paths and bytes the root held last time, to size the arena once.
    pub(super) expect: (usize, usize),
    pub(super) cache: Option<WalkCache<'a>>,
}

#[derive(Default)]
struct Progress {
    files: usize,
    folders: usize,
    dirs_walked: usize,
    full: bool,
    queue: VecDeque<Folder>,
    entries: Vec<(DirEntry, OsString)>,
    relative: String,
    recorded_chains: Vec<(String, RuleFiles, FolderChain, bool)>,
}

impl Walk<'_> {
    pub(super) fn run(&self, root: &Path) -> Option<Walked> {
        self.run_subtree(root, "", FolderChain::default(), 0)
    }

    pub(super) fn run_subtree(
        &self,
        root: &Path,
        start_relative: &str,
        start_chain: FolderChain,
        start_depth: usize,
    ) -> Option<Walked> {
        let start_path = if start_relative.is_empty() {
            root.to_path_buf()
        } else {
            root.join(start_relative)
        };
        if !start_relative.is_empty() {
            let Ok(meta) = fs::symlink_metadata(&start_path) else {
                return Some(Walked {
                    arena: PathArena::default(),
                    truncated: false,
                    dirs_walked: 0,
                });
            };
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Some(Walked {
                    arena: PathArena::default(),
                    truncated: false,
                    dirs_walked: 0,
                });
            }
        }
        let (paths, bytes) = self.expect;
        let mut arena = PathArena::with_capacity(paths + paths / 16, bytes + bytes / 16);
        let mut progress = Progress {
            queue: VecDeque::from([Folder {
                path: start_path,
                relative: start_relative.to_owned(),
                chain: start_chain,
                depth: start_depth,
            }]),
            ..Progress::default()
        };
        while let Some(folder) = progress.queue.pop_front() {
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            self.visit(folder, &mut arena, &mut progress);
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            if progress.full {
                break;
            }
        }
        if let Some(wc) = &self.cache
            && !progress.recorded_chains.is_empty()
        {
            wc.cache.record_folder_chains(
                &wc.key,
                wc.root_identity,
                wc.ignore_gen,
                std::mem::take(&mut progress.recorded_chains),
            );
        }
        arena.trim_slack();
        Some(Walked {
            arena,
            truncated: progress.full,
            dirs_walked: progress.dirs_walked,
        })
    }

    fn visit(&self, folder: Folder, found: &mut PathArena, progress: &mut Progress) {
        if progress.files >= self.room {
            progress.full = true;
            return;
        }
        let Ok(listing) = fs::read_dir(&folder.path) else {
            return;
        };
        progress.dirs_walked += 1;
        let remaining = self.room - progress.files;
        let entry_cap = remaining
            .saturating_add(FOLDER_ENTRY_SLACK)
            .min(MAX_FOLDER_BUFFERED_ENTRIES);
        let mut entries = std::mem::take(&mut progress.entries);
        let mut rule_files = RuleFiles::default();
        let mut listing_iter = listing.flatten();
        let mut overflowed = false;
        for entry in &mut listing_iter {
            let name = entry.file_name();
            rule_files.note(&name);
            if !skip_workspace_directory_name(&name) {
                entries.push((entry, name));
                if entries.len() >= entry_cap {
                    overflowed = true;
                    break;
                }
            }
        }
        let rule_files = if overflowed {
            RuleFiles::probe(&folder.path)
        } else {
            rule_files
        };
        let chain = if let Some(wc) = &self.cache
            && let Some(cached) = wc.cache.cached_folder_enter(
                &wc.key,
                wc.root_identity,
                wc.ignore_gen,
                &folder.relative,
                rule_files,
            ) {
            cached
        } else {
            let entered = self
                .rules
                .enter(&folder.chain, &folder.relative, rule_files);
            if self.cache.is_some() && progress.recorded_chains.len() < MAX_CACHED_CHAINS_PER_ROOT {
                progress.recorded_chains.push((
                    folder.relative.clone(),
                    rule_files,
                    entered.clone(),
                    false,
                ));
            }
            entered
        };
        for (entry, name) in entries.drain(..) {
            if self.stop.load(Ordering::Relaxed)
                || !self.admit(&folder, &chain, &entry, &name, found, progress)
            {
                break;
            }
        }
        if overflowed && !progress.full {
            for entry in listing_iter {
                if self.stop.load(Ordering::Relaxed) {
                    break;
                }
                let name = entry.file_name();
                if skip_workspace_directory_name(&name) {
                    continue;
                }
                if !self.admit(&folder, &chain, &entry, &name, found, progress) {
                    break;
                }
            }
        }
        if entries.capacity() > MAX_RETAINED_ENTRIES_CAPACITY {
            entries = Vec::new();
        }
        progress.entries = entries;
    }

    /// Returns false once the walk is full.
    fn admit(
        &self,
        folder: &Folder,
        chain: &FolderChain,
        entry: &DirEntry,
        name: &OsString,
        found: &mut PathArena,
        progress: &mut Progress,
    ) -> bool {
        let Some(name) = name.to_str() else {
            return true;
        };
        if name.contains('/') || name.contains('\\') || is_sage_atomic_temp_name(name) {
            return true;
        }
        let relative = &mut progress.relative;
        relative.clear();
        if !folder.relative.is_empty() {
            relative.push_str(&folder.relative);
            relative.push('/');
        }
        relative.push_str(name);
        if relative.len() > MAX_INDEXED_PATH_BYTES {
            return true;
        }
        let Ok(file_type) = entry.file_type() else {
            return true;
        };
        if file_type.is_symlink()
            || self.excluded.matches(relative)
            || self.rules.is_ignored(chain, relative, file_type.is_dir())
        {
            return true;
        }
        if file_type.is_dir() {
            if folder.depth >= MAX_SEARCH_DEPTH {
                return true;
            }
            if progress.folders >= MAX_WALK_FOLDERS {
                progress.full = true;
                return false;
            }
            progress.folders += 1;
            progress.queue.push_back(Folder {
                path: entry.path(),
                relative: relative.clone(),
                chain: chain.clone(),
                depth: folder.depth + 1,
            });
        } else if file_type.is_file() {
            if progress.files >= self.room {
                progress.full = true;
                return false;
            }
            progress.files += 1;
            found.push(relative);
        }
        true
    }
}
