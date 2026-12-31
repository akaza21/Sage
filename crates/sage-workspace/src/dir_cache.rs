//! Generation-scoped directory listing, ignore-chain, and negative-probe cache
//! shared across Explorer listings and Quick Open path indexing (`#1406`).

mod paths;
mod state;

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sage_core::sync::lock;
use sage_domain::project::DirectoryListing;

use crate::{
    RootIdentity,
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles},
};

pub use paths::{is_ignore_or_repo_rule_path, is_sage_atomic_temp_name, is_sage_atomic_temp_path};
use paths::{normalize_rel, parent_rel, trim_map_to_cap};
use state::{CachedChainEntry, CachedListingEntry, CachedRootState, DirCacheState};
pub use state::{
    DirCacheStats, InvalidationOutcome, ListingOptionsSig, MAX_CACHED_CHAINS_PER_ROOT,
    MAX_CACHED_DIRS_PER_ROOT, MAX_CACHED_ROOTS, RootCacheKey,
};

static GLOBAL_DIR_CACHE: LazyLock<DirCache> = LazyLock::new(DirCache::new);

/// Returns the process-wide shared directory and ignore-chain cache.
pub fn shared() -> &'static DirCache {
    &GLOBAL_DIR_CACHE
}

/// Bounded per-root generation-scoped cache of compiled `IgnoreRules`,
/// `FolderChain`s (including negative `RuleFiles` probes), and `DirectoryListing`s.
#[derive(Default)]
pub struct DirCache {
    state: Mutex<DirCacheState>,
    listing_hits: AtomicU64,
    listing_misses: AtomicU64,
    chain_hits: AtomicU64,
    chain_misses: AtomicU64,
    rule_probes: AtomicU64,
}

impl DirCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> DirCacheStats {
        DirCacheStats {
            listing_hits: self.listing_hits.load(Ordering::Relaxed),
            listing_misses: self.listing_misses.load(Ordering::Relaxed),
            chain_hits: self.chain_hits.load(Ordering::Relaxed),
            chain_misses: self.chain_misses.load(Ordering::Relaxed),
            rule_probes: self.rule_probes.load(Ordering::Relaxed),
        }
    }

    pub fn clear(&self) {
        lock(&self.state).roots.clear();
    }

    pub fn ignore_generation(&self, project_id: &str, root_id: &str) -> Option<u64> {
        let key = RootCacheKey::new(project_id, root_id);
        lock(&self.state).roots.get(&key).map(|e| e.ignore_gen)
    }

    /// Returns shared `Arc<IgnoreRules>` and current `ignore_gen`, resetting
    /// cached chains/listings if root identity or ignore config changed.
    pub fn rules_for_root(
        &self,
        key: &RootCacheKey,
        root: &Path,
        root_identity: RootIdentity,
        use_ignore_files: bool,
        global_excludes: Option<&Path>,
    ) -> (Arc<IgnoreRules>, u64) {
        {
            let mut state = lock(&self.state);
            let seq = state.next_seq();
            if let Some(entry) = state.roots.get_mut(key)
                && entry.matches_config(root, root_identity, use_ignore_files, global_excludes)
            {
                entry.last_used_seq = seq;
                return (Arc::clone(&entry.rules), entry.ignore_gen);
            }
        }
        let fresh_rules = Arc::new(IgnoreRules::load(root, use_ignore_files, global_excludes));
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        if let Some(entry) = state.roots.get_mut(key)
            && entry.matches_config(root, root_identity, use_ignore_files, global_excludes)
        {
            entry.last_used_seq = seq;
            return (Arc::clone(&entry.rules), entry.ignore_gen);
        }
        let next_gen = state
            .roots
            .get(key)
            .map_or(1, |prev| prev.ignore_gen.saturating_add(1));
        state.roots.insert(
            key.clone(),
            CachedRootState {
                root: root.to_path_buf(),
                root_identity,
                use_ignore_files,
                global_excludes: global_excludes.map(Path::to_path_buf),
                ignore_gen: next_gen,
                rules: Arc::clone(&fresh_rules),
                chains: HashMap::new(),
                listings: HashMap::new(),
                last_used_seq: seq,
            },
        );
        trim_map_to_cap(&mut state.roots, MAX_CACHED_ROOTS, |r| r.last_used_seq);
        (fresh_rules, next_gen)
    }

    /// Resolves `(rules, chain, folder_ignored, ignore_gen)` for `relative`,
    /// reusing cached ancestor chains and negative `RuleFiles` probes.
    #[expect(
        clippy::too_many_arguments,
        reason = "cache lookup scopes by root key, identity, path, leaf hint, ignore settings, and bypass flag"
    )]
    pub fn chain_for(
        &self,
        key: &RootCacheKey,
        root: &Path,
        root_identity: RootIdentity,
        relative: &str,
        leaf_files: Option<RuleFiles>,
        use_ignore_files: bool,
        global_excludes: Option<&Path>,
        bypass_leaf: bool,
    ) -> (Arc<IgnoreRules>, FolderChain, bool, u64) {
        let (rules, ignore_gen) =
            self.rules_for_root(key, root, root_identity, use_ignore_files, global_excludes);
        if !use_ignore_files {
            return (rules, FolderChain::default(), false, ignore_gen);
        }
        let start = {
            let mut state = lock(&self.state);
            let seq = state.next_seq();
            if let Some(entry) = state.roots.get_mut(key)
                && entry.root_identity == root_identity
                && entry.ignore_gen == ignore_gen
            {
                entry.last_used_seq = seq;
                if !bypass_leaf
                    && let Some(cached) = entry.chains.get_mut(relative)
                    && leaf_files.is_none_or(|files| cached.rule_files == files)
                {
                    cached.used_seq = seq;
                    self.chain_hits.fetch_add(1, Ordering::Relaxed);
                    return (
                        rules,
                        cached.chain.clone(),
                        cached.folder_ignored,
                        ignore_gen,
                    );
                }
                entry.deepest_ancestor(relative, bypass_leaf, seq)
            } else {
                None
            }
        };
        if let Some((_, chain, true)) = &start {
            self.chain_hits.fetch_add(1, Ordering::Relaxed);
            return (rules, chain.clone(), true, ignore_gen);
        }
        self.chain_misses.fetch_add(1, Ordering::Relaxed);
        let (start_prefix, start_chain) = match start {
            Some((prefix, chain, false)) => (Some(prefix), chain),
            _ => (None, FolderChain::default()),
        };
        let mut computed = Vec::new();
        let (chain, ignored) = rules.chain_for_from(
            start_prefix.as_deref(),
            start_chain,
            relative,
            leaf_files,
            |path, files, chain, folder_ignored, probed| {
                if probed {
                    self.rule_probes.fetch_add(1, Ordering::Relaxed);
                }
                computed.push((path.to_owned(), files, chain.clone(), folder_ignored));
            },
        );
        self.record_folder_chains(key, root_identity, ignore_gen, computed);
        (rules, chain, ignored, ignore_gen)
    }

    pub(crate) fn cached_folder_enter(
        &self,
        key: &RootCacheKey,
        root_identity: RootIdentity,
        ignore_gen: u64,
        relative: &str,
        rule_files: RuleFiles,
    ) -> Option<FolderChain> {
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        let entry = state.roots.get_mut(key)?;
        if entry.root_identity != root_identity || entry.ignore_gen != ignore_gen {
            return None;
        }
        let cached = entry.chains.get_mut(relative)?;
        if cached.rule_files == rule_files && !cached.folder_ignored {
            cached.used_seq = seq;
            entry.last_used_seq = seq;
            self.chain_hits.fetch_add(1, Ordering::Relaxed);
            return Some(cached.chain.clone());
        }
        None
    }

    pub(crate) fn record_folder_chains(
        &self,
        key: &RootCacheKey,
        root_identity: RootIdentity,
        ignore_gen: u64,
        entries: Vec<(String, RuleFiles, FolderChain, bool)>,
    ) {
        if entries.is_empty() {
            return;
        }
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        let Some(root) = state.roots.get_mut(key) else {
            return;
        };
        if root.root_identity != root_identity || root.ignore_gen != ignore_gen {
            return;
        }
        root.last_used_seq = seq;
        for (path, rule_files, chain, folder_ignored) in entries {
            root.chains.insert(
                path,
                CachedChainEntry {
                    rule_files,
                    chain,
                    folder_ignored,
                    used_seq: seq,
                },
            );
        }
        trim_map_to_cap(&mut root.chains, MAX_CACHED_CHAINS_PER_ROOT, |c| c.used_seq);
    }

    pub(crate) fn get_listing(
        &self,
        key: &RootCacheKey,
        root_identity: RootIdentity,
        relative: &str,
        options_sig: ListingOptionsSig,
        expected_dir_gen: u64,
    ) -> Option<DirectoryListing> {
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        let entry = state.roots.get_mut(key)?;
        if entry.root_identity != root_identity {
            return None;
        }
        let ignore_gen = entry.ignore_gen;
        let cached = entry
            .listings
            .get_mut(&(relative.to_owned(), options_sig))?;
        if cached.dir_gen == expected_dir_gen && cached.ignore_gen == ignore_gen {
            cached.used_seq = seq;
            entry.last_used_seq = seq;
            self.listing_hits.fetch_add(1, Ordering::Relaxed);
            return Some(cached.listing.clone());
        }
        None
    }

    pub(crate) fn note_listing_miss(&self) {
        self.listing_misses.fetch_add(1, Ordering::Relaxed);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "listing insert validates root identity and both directory and ignore generations"
    )]
    pub(crate) fn put_listing(
        &self,
        key: &RootCacheKey,
        root_identity: RootIdentity,
        relative: String,
        options_sig: ListingOptionsSig,
        dir_gen: u64,
        ignore_gen: u64,
        listing: DirectoryListing,
    ) {
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        let Some(entry) = state.roots.get_mut(key) else {
            return;
        };
        if entry.root_identity != root_identity || entry.ignore_gen != ignore_gen {
            return;
        }
        entry.last_used_seq = seq;
        entry.listings.insert(
            (relative, options_sig),
            CachedListingEntry {
                listing,
                dir_gen,
                ignore_gen,
                used_seq: seq,
            },
        );
        trim_map_to_cap(&mut entry.listings, MAX_CACHED_DIRS_PER_ROOT, |l| {
            l.used_seq
        });
    }

    pub fn invalidate_paths(
        &self,
        project_id: &str,
        root_id: &str,
        changed_paths: &[String],
        has_symlink_or_worktree_change: bool,
    ) -> InvalidationOutcome {
        let real_paths: Vec<String> = changed_paths
            .iter()
            .map(|path| normalize_rel(path))
            .filter(|path| !is_sage_atomic_temp_path(path))
            .collect();
        if real_paths.is_empty() && !has_symlink_or_worktree_change {
            return InvalidationOutcome::IgnoredAtomicTemp;
        }
        let full_root = has_symlink_or_worktree_change
            || real_paths
                .iter()
                .any(|path| is_ignore_or_repo_rule_path(path));
        let key = RootCacheKey::new(project_id, root_id);
        let mut state = lock(&self.state);
        if full_root {
            if let Some(entry) = state.roots.get_mut(&key) {
                entry.ignore_gen = entry.ignore_gen.saturating_add(1);
                entry.chains.clear();
                entry.listings.clear();
            }
            return InvalidationOutcome::FullRoot;
        }
        let mut dirty_dirs = BTreeSet::new();
        for path in &real_paths {
            dirty_dirs.insert(parent_rel(path).to_owned());
            if !path.is_empty() {
                dirty_dirs.insert(path.clone());
            }
        }
        let dirty_vec: Vec<String> = dirty_dirs.into_iter().collect();
        if let Some(entry) = state.roots.get_mut(&key) {
            entry.drop_dirty(&dirty_vec);
        }
        InvalidationOutcome::TargetedDirs(dirty_vec)
    }

    pub fn invalidate_dirs(&self, project_id: &str, root_id: &str, dirty_dirs: &[String]) {
        let normalized: Vec<String> = dirty_dirs.iter().map(|dir| normalize_rel(dir)).collect();
        let key = RootCacheKey::new(project_id, root_id);
        if let Some(entry) = lock(&self.state).roots.get_mut(&key) {
            entry.drop_dirty(&normalized);
        }
    }

    pub fn invalidate_root(&self, project_id: &str, root_id: &str) {
        lock(&self.state)
            .roots
            .remove(&RootCacheKey::new(project_id, root_id));
    }

    pub fn invalidate_project(&self, project_id: &str) {
        lock(&self.state)
            .roots
            .retain(|key, _| key.project_id != project_id);
    }
}

pub fn invalidate_paths(
    project_id: &str,
    root_id: &str,
    changed_paths: &[String],
    has_symlink_or_worktree_change: bool,
) -> InvalidationOutcome {
    shared().invalidate_paths(
        project_id,
        root_id,
        changed_paths,
        has_symlink_or_worktree_change,
    )
}

pub fn invalidate_dirs(project_id: &str, root_id: &str, dirty_dirs: &[String]) {
    shared().invalidate_dirs(project_id, root_id, dirty_dirs);
}

pub fn invalidate_root(project_id: &str, root_id: &str) {
    shared().invalidate_root(project_id, root_id);
}

pub fn invalidate_project(project_id: &str) {
    shared().invalidate_project(project_id);
}

pub fn stats() -> DirCacheStats {
    shared().stats()
}
