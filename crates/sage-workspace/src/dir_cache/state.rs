//! Bounded root state and cache types for `dir_cache` (`#1406`).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use sage_domain::project::DirectoryListing;

use crate::{
    RootIdentity,
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
};

use super::paths::{parent_rel, path_within};

/// Maximum roots retained in the shared directory and ignore-chain cache.
pub const MAX_CACHED_ROOTS: usize = 16;
/// Maximum cached Explorer directory listings retained per root.
pub const MAX_CACHED_DIRS_PER_ROOT: usize = 256;
/// Maximum cached folder ignore chains (including negative probes) per root.
pub const MAX_CACHED_CHAINS_PER_ROOT: usize = 4_096;

/// Identifies one root inside one project for cache scoping.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootCacheKey {
    pub project_id: String,
    pub root_id: String,
}

impl RootCacheKey {
    pub fn new(project_id: impl Into<String>, root_id: impl Into<String>) -> Self {
        Self {
            project_id: project_id.into(),
            root_id: root_id.into(),
        }
    }
}

/// Compact signature of `ListDirectoryOptions` used to key cached listings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListingOptionsSig {
    pub max_entries: Option<usize>,
    pub include_byte_len: bool,
    pub hide_ignored: bool,
    pub excluded_sig: u64,
    pub skip_root_target: bool,
}

/// Read-only counters tracking cache reuse and disk probes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirCacheStats {
    pub listing_hits: u64,
    pub listing_misses: u64,
    pub chain_hits: u64,
    pub chain_misses: u64,
    pub rule_probes: u64,
}

/// Result of invalidating paths against a cached root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidationOutcome {
    /// Every reported path was a transient Sage atomic-save temporary file.
    IgnoredAtomicTemp,
    /// Only the listed directories and their cached descendants were dropped.
    TargetedDirs(Vec<String>),
    /// An ignore file, `.git` metadata, symlink, or worktree changed; the whole
    /// root's chains and listings were cleared and its `ignore_gen` advanced.
    FullRoot,
}

pub(super) struct CachedChainEntry {
    pub(super) rule_files: RuleFiles,
    pub(super) chain: FolderChain,
    pub(super) folder_ignored: bool,
    pub(super) used_seq: u64,
}

pub(super) struct CachedListingEntry {
    pub(super) listing: DirectoryListing,
    pub(super) dir_gen: u64,
    pub(super) ignore_gen: u64,
    pub(super) used_seq: u64,
}

pub(super) struct CachedRootState {
    pub(super) root: PathBuf,
    pub(super) root_identity: RootIdentity,
    pub(super) use_ignore_files: bool,
    pub(super) global_excludes: Option<PathBuf>,
    pub(super) ignore_gen: u64,
    pub(super) rules: Arc<IgnoreRules>,
    pub(super) chains: HashMap<String, CachedChainEntry>,
    pub(super) listings: HashMap<(String, ListingOptionsSig), CachedListingEntry>,
    pub(super) last_used_seq: u64,
}

impl CachedRootState {
    pub(super) fn matches_config(
        &self,
        root: &Path,
        root_identity: RootIdentity,
        use_ignore_files: bool,
        global_excludes: Option<&Path>,
    ) -> bool {
        self.root == root
            && self.root_identity == root_identity
            && self.use_ignore_files == use_ignore_files
            && self.global_excludes.as_deref() == global_excludes
    }

    pub(super) fn drop_dirty(&mut self, dirty_dirs: &[String]) {
        if dirty_dirs.is_empty() {
            return;
        }
        self.listings.retain(|(dir, _), _| {
            !dirty_dirs
                .iter()
                .any(|dirty| dir == dirty || (!dirty.is_empty() && path_within(dir, dirty)))
        });
        self.chains.retain(|dir, _| {
            !dirty_dirs
                .iter()
                .any(|dirty| !dirty.is_empty() && path_within(dir, dirty))
        });
    }

    pub(super) fn deepest_ancestor(
        &mut self,
        relative: &str,
        exclude_self: bool,
        seq: u64,
    ) -> Option<(String, FolderChain, bool)> {
        let mut candidate = relative;
        if exclude_self {
            if candidate.is_empty() {
                return None;
            }
            candidate = parent_rel(candidate);
        }
        loop {
            if let Some(entry) = self.chains.get_mut(candidate) {
                entry.used_seq = seq;
                return Some((
                    candidate.to_owned(),
                    entry.chain.clone(),
                    entry.folder_ignored,
                ));
            }
            if candidate.is_empty() {
                return None;
            }
            candidate = parent_rel(candidate);
        }
    }
}

#[derive(Default)]
pub(super) struct DirCacheState {
    pub(super) seq: u64,
    pub(super) roots: HashMap<RootCacheKey, CachedRootState>,
}

impl DirCacheState {
    pub(super) fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }
}
