//! Keyed in-flight deduplication, bounded branch LRU cache, and per-host
//! account-identity partitioning for pull-request lookups (#1434).

use std::{collections::HashMap, time::Instant};

use crate::forge::{PrKey, graphql::PrFieldSet};

const MAX_CACHED_BRANCHES: usize = 16;
const MAX_IDENTITY_HOSTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum InFlightTarget {
    Number(u64),
    Branch(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct InFlightKey {
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) account_identity: u64,
    pub(crate) target: InFlightTarget,
}

impl InFlightKey {
    pub(crate) fn for_number(key: &PrKey, account_identity: u64) -> Self {
        Self {
            host: key.host.clone(),
            owner: key.owner.clone(),
            repo: key.repo.clone(),
            account_identity,
            target: InFlightTarget::Number(key.number),
        }
    }

    pub(crate) fn for_branch(
        host: &str,
        owner: &str,
        repo: &str,
        account_identity: u64,
        branch: &str,
    ) -> Self {
        Self {
            host: host.to_owned(),
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            account_identity,
            target: InFlightTarget::Branch(branch.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct BranchCacheKey {
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) account_identity: u64,
    pub(crate) branch: String,
}

impl BranchCacheKey {
    pub(crate) fn new(
        host: &str,
        owner: &str,
        repo: &str,
        account_identity: u64,
        branch: &str,
    ) -> Self {
        Self {
            host: host.to_owned(),
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            account_identity,
            branch: branch.to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CachedBranch {
    pub(crate) keys: Vec<PrKey>,
    pub(crate) total: usize,
    pub(crate) due: Instant,
    pub(crate) error: Option<String>,
    last_touched: u64,
}

#[derive(Default)]
pub(crate) struct PrDedup {
    host_identities: HashMap<String, u64>,
    in_flight: HashMap<InFlightKey, PrFieldSet>,
    branch_cache: HashMap<BranchCacheKey, CachedBranch>,
    cache_seq: u64,
}

impl PrDedup {
    fn next_seq(&mut self) -> u64 {
        self.cache_seq = self.cache_seq.wrapping_add(1);
        self.cache_seq
    }

    pub(crate) fn current_identity(&self, host: &str) -> Option<u64> {
        self.host_identities.get(host).copied()
    }

    /// Records the observed `identity` for `host`. Returns `true` when `host`
    /// previously held a different identity (an account switch occurred).
    pub(crate) fn sync_host_identity(&mut self, host: &str, identity: u64) -> bool {
        if let Some(&previous) = self.host_identities.get(host) {
            if previous == identity {
                return false;
            }
            self.host_identities.insert(host.to_owned(), identity);
            self.invalidate_host(host);
            return true;
        }
        if self.host_identities.len() >= MAX_IDENTITY_HOSTS {
            self.host_identities.clear();
        }
        self.host_identities.insert(host.to_owned(), identity);
        false
    }

    pub(crate) fn known_hosts(&self) -> Vec<String> {
        self.host_identities.keys().cloned().collect()
    }

    pub(crate) fn is_covered(&self, key: &InFlightKey, requested: PrFieldSet) -> bool {
        self.in_flight
            .get(key)
            .is_some_and(|&active| requested <= active)
    }

    pub(crate) fn active_fields(&self, key: &InFlightKey) -> Option<PrFieldSet> {
        self.in_flight.get(key).copied()
    }

    pub(crate) fn mark_in_flight(&mut self, key: InFlightKey, fields: PrFieldSet) {
        self.in_flight
            .entry(key)
            .and_modify(|existing| *existing = (*existing).max(fields))
            .or_insert(fields);
    }

    pub(crate) fn clear_in_flight(&mut self, key: &InFlightKey) {
        self.in_flight.remove(key);
    }

    pub(crate) fn save_branch(
        &mut self,
        key: BranchCacheKey,
        keys: Vec<PrKey>,
        total: usize,
        due: Instant,
        error: Option<String>,
    ) {
        let seq = self.next_seq();
        if !self.branch_cache.contains_key(&key)
            && self.branch_cache.len() >= MAX_CACHED_BRANCHES
            && let Some(evict) = self
                .branch_cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_touched)
                .map(|(k, _)| k.clone())
        {
            self.branch_cache.remove(&evict);
        }
        self.branch_cache.insert(
            key,
            CachedBranch {
                keys,
                total,
                due,
                error,
                last_touched: seq,
            },
        );
    }

    pub(crate) fn get_fresh_branch(
        &mut self,
        key: &BranchCacheKey,
        now: Instant,
    ) -> Option<CachedBranch> {
        let is_fresh = self
            .branch_cache
            .get(key)
            .is_some_and(|cached| cached.due > now);
        if !is_fresh {
            self.branch_cache.remove(key);
            return None;
        }
        let seq = self.next_seq();
        let entry = self.branch_cache.get_mut(key)?;
        entry.last_touched = seq;
        Some(entry.clone())
    }

    pub(crate) fn invalidate_branch(&mut self, key: &BranchCacheKey) {
        self.branch_cache.remove(key);
    }

    pub(crate) fn invalidate_host(&mut self, host: &str) {
        self.in_flight.retain(|k, _| k.host != host);
        self.branch_cache.retain(|k, _| k.host != host);
    }

    pub(crate) fn clear_branches(&mut self) {
        self.branch_cache.clear();
    }
}
