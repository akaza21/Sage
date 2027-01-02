//! The pull-request registry: one entry per [`PrKey`] however many chats
//! link it, the links themselves, the subscribed branch, and when each entry
//! is next due (open/draft/unknown 2 min, merged/closed and not-found 24 h,
//! failures back off 1 → 15 min, a rate limit until its reset).

use sage_core::sync::lock;
use std::{
    collections::HashMap,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

use sage_workbench_store::{PullRequestRecord, PullRequestState};
use tokio::sync::Semaphore;

use crate::{
    forge::{PrKey, RemoteIdentity},
    pr_dedup::{BranchCacheKey, PrDedup},
};

pub(crate) const MAX_ENTRIES: usize = 256;
pub(crate) const MAX_LINKS_PER_CHAT: usize = 64;
pub(crate) const MAX_LINKED_CHATS: usize = 512;
pub(crate) const MAX_URLS_PER_LINK: usize = 8;
const MAX_GH_PROCESSES: usize = 2;
const MAX_COMPACT_REPOS: usize = 64;
const COMPACT_TTL: Duration = Duration::from_secs(15 * 60);
const ACTIVE_TTL: Duration = Duration::from_secs(120);
const SETTLED_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const BACKOFF_SECS: [u64; 5] = [60, 120, 240, 480, 900];
pub(crate) const TICK: Duration = Duration::from_secs(60);
pub(crate) const MAX_BATCHES_PER_TICK: usize = 4;
pub(crate) const MAX_BRANCH_TARGETS: usize = 4;

pub(crate) struct PrEntry {
    pub(crate) record: PullRequestRecord,
    pub(crate) due: Instant,
    pub(crate) failures: u32,
    pub(crate) in_flight: bool,
    pub(crate) body_fetched: bool,
    pub(crate) want_body_preview: bool,
    pub(crate) link_refs: u16,
    pub(crate) last_touched: u64,
}

/// The current branch of one repository root while a surface shows its pull requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BranchTarget {
    pub(crate) project_id: String,
    pub(crate) root_id: String,
    pub(crate) is_child_repo: bool,
    pub(crate) remote: RemoteIdentity,
    pub(crate) branch: String,
}

pub(crate) struct BranchSlot {
    pub(crate) target: BranchTarget,
    pub(crate) keys: Vec<PrKey>,
    pub(crate) total: usize,
    pub(crate) due: Option<Instant>,
    pub(crate) error: Option<String>,
    pub(crate) in_flight: bool,
}

impl BranchSlot {
    pub(crate) fn new(target: BranchTarget) -> Self {
        Self {
            target,
            keys: Vec::new(),
            total: 0,
            due: None,
            error: None,
            in_flight: false,
        }
    }

    pub(crate) fn matches(&self, req: &crate::forge::graphql::BatchRequest) -> bool {
        self.target.remote.host == req.host
            && self.target.remote.owner == req.owner
            && self.target.remote.repo == req.repo
            && Some(self.target.branch.as_str()) == req.branch.as_deref()
    }
}

#[derive(Default)]
pub(crate) struct PrState {
    pub(crate) entries: HashMap<PrKey, PrEntry>,
    pub(crate) links: HashMap<String, Vec<PrKey>>,
    pub(crate) chat_touched: HashMap<String, u64>,
    pub(crate) branches: Vec<BranchSlot>,
    pub(crate) branch_desired_project: Option<String>,
    /// Bumped by every subscribe call so a late resolution cannot resurrect
    /// an unsubscribed or superseded branch.
    pub(crate) branch_sub_gen: u64,
    pub(crate) touch_seq: u64,
    /// Repositories whose batch overflowed stdout and omit `bodyText` until expiry.
    pub(crate) compact_repos: HashMap<(String, String, String), Instant>,
    pub(crate) dedup: PrDedup,
}

pub(crate) struct PrRegistry {
    state: Mutex<PrState>,
    pub(crate) persist_gate: Mutex<()>,
    pub(crate) gh_slots: Semaphore,
    pub(crate) focused: AtomicBool,
}

impl Default for PrRegistry {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            persist_gate: Mutex::default(),
            gh_slots: Semaphore::new(MAX_GH_PROCESSES),
            focused: AtomicBool::new(true),
        }
    }
}

impl PrRegistry {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, PrState> {
        lock(&self.state)
    }
}

impl PrState {
    pub(crate) fn is_linked(&self, key: &PrKey) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.link_refs > 0)
    }

    pub(crate) fn tracked_hosts(&self) -> Vec<String> {
        let mut hosts = self.dedup.known_hosts();
        for key in self.entries.keys() {
            if !hosts.contains(&key.host) {
                hosts.push(key.host.clone());
            }
        }
        for slot in &self.branches {
            if !hosts.contains(&slot.target.remote.host) {
                hosts.push(slot.target.remote.host.clone());
            }
        }
        hosts
    }

    /// Applies an observed `identity` for `host`. If the account changed,
    /// purges all cached PR metadata and branch state for `host` immediately so
    /// private PR details never cross accounts.
    pub(crate) fn ensure_host_identity(&mut self, host: &str, identity: u64) -> bool {
        if !self.dedup.sync_host_identity(host, identity) {
            return false;
        }
        self.purge_host_for_account_switch(host);
        true
    }

    fn purge_host_for_account_switch(&mut self, host: &str) {
        let now = Instant::now();
        self.dedup.invalidate_host(host);
        self.compact_repos.retain(|(h, _, _), _| h != host);
        self.entries
            .retain(|key, entry| key.host != host || entry.link_refs > 0);
        for (key, entry) in &mut self.entries {
            if key.host == host {
                entry.record = placeholder(key);
                entry.due = now;
                entry.failures = 0;
                entry.in_flight = false;
                entry.body_fetched = false;
                entry.want_body_preview = false;
            }
        }
        for slot in &mut self.branches {
            if slot.target.remote.host == host {
                slot.keys.clear();
                slot.total = 0;
                slot.due = None;
                slot.error = None;
                slot.in_flight = false;
            }
        }
    }

    pub(crate) fn stash_branch_slot(&mut self, slot: &BranchSlot, now: Instant) {
        let Some(due) = slot.due.filter(|due| *due > now) else {
            return;
        };
        if slot.in_flight {
            return;
        }
        let Some(identity) = self.dedup.current_identity(&slot.target.remote.host) else {
            return;
        };
        let key = BranchCacheKey::new(
            &slot.target.remote.host,
            &slot.target.remote.owner,
            &slot.target.remote.repo,
            identity,
            &slot.target.branch,
        );
        self.dedup
            .save_branch(key, slot.keys.clone(), slot.total, due, slot.error.clone());
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    pub(crate) fn touch_chat_key(&mut self, chat_id: &str, key: &PrKey) {
        let seq = self.next_touch();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_touched = seq;
        }
        if self.links.contains_key(chat_id) {
            self.chat_touched.insert(chat_id.to_owned(), seq);
        }
    }

    pub(crate) fn note_compact_repo(&mut self, host: &str, owner: &str, repo: &str, now: Instant) {
        self.compact_repos.retain(|_, until| *until > now);
        let key = (host.to_owned(), owner.to_owned(), repo.to_owned());
        if !self.compact_repos.contains_key(&key) && self.compact_repos.len() >= MAX_COMPACT_REPOS {
            self.compact_repos.clear();
        }
        self.compact_repos.insert(key, now + COMPACT_TTL);
    }

    pub(crate) fn ensure_chat_slot(&mut self, chat_id: &str) {
        if self.links.contains_key(chat_id) || self.links.len() < MAX_LINKED_CHATS {
            return;
        }
        let lru_chat = self
            .links
            .keys()
            .min_by_key(|chat| self.chat_touched.get(*chat).copied().unwrap_or(0))
            .cloned();
        if let Some(chat) = lru_chat {
            self.chat_touched.remove(&chat);
            if let Some(keys) = self.links.remove(&chat) {
                for key in keys {
                    if let Some(entry) = self.entries.get_mut(&key) {
                        entry.link_refs = entry.link_refs.saturating_sub(1);
                    }
                }
            }
        }
    }

    /// Inserts a live link at `index` (clamped to current length) so callers
    /// scanning newest-first place new links at their scan position rather than
    /// reversing multi-turn batches or promoting older continuations to the front.
    pub(crate) fn add_link_at(&mut self, chat_id: &str, index: usize, key: PrKey) -> usize {
        let seq = self.next_touch();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.link_refs = entry.link_refs.saturating_add(1);
            entry.last_touched = seq;
        }
        self.chat_touched.insert(chat_id.to_owned(), seq);
        let list = self.links.entry(chat_id.to_owned()).or_default();
        let pos = index.min(list.len());
        list.insert(pos, key);
        pos
    }

    pub(crate) fn add_restored_link(&mut self, chat_id: &str, key: PrKey) {
        let seq = self.next_touch();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.link_refs = entry.link_refs.saturating_add(1);
            entry.last_touched = seq;
        }
        self.chat_touched.insert(chat_id.to_owned(), seq);
        self.links.entry(chat_id.to_owned()).or_default().push(key);
    }

    fn evict_entry(&mut self, key: &PrKey) {
        let had_links = self.entries.remove(key).is_some_and(|e| e.link_refs > 0);
        if had_links {
            self.links.retain(|_, keys| {
                keys.retain(|k| k != key);
                !keys.is_empty()
            });
            self.chat_touched
                .retain(|chat, _| self.links.contains_key(chat));
        }
    }

    /// Adds an entry, evicting the oldest unlinked entry first, or the oldest
    /// linked entry when `allow_evict_linked` is true. Returns whether `key` is
    /// present in `entries` after the call.
    pub(crate) fn admit(
        &mut self,
        key: PrKey,
        record: PullRequestRecord,
        due: Instant,
        allow_evict_linked: bool,
    ) -> bool {
        let seq = self.next_touch();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_touched = seq;
            return true;
        }
        if self.entries.len() >= MAX_ENTRIES {
            let mut unlinked: Option<(u64, &PrKey)> = None;
            let mut linked: Option<(u64, &PrKey)> = None;
            for (candidate, entry) in &self.entries {
                if self.branches.iter().any(|b| b.keys.contains(candidate)) {
                    continue;
                }
                if entry.link_refs == 0 {
                    if unlinked.is_none_or(|(t, _)| entry.last_touched < t) {
                        unlinked = Some((entry.last_touched, candidate));
                    }
                } else if allow_evict_linked && linked.is_none_or(|(t, _)| entry.last_touched < t) {
                    linked = Some((entry.last_touched, candidate));
                }
            }
            let Some(evict) = unlinked.or(linked).map(|(_, k)| k.clone()) else {
                return false;
            };
            self.evict_entry(&evict);
        }
        let body_fetched = record.body_preview.is_some();
        self.entries.insert(
            key,
            PrEntry {
                record,
                due,
                failures: 0,
                in_flight: false,
                body_fetched,
                want_body_preview: false,
                link_refs: 0,
                last_touched: seq,
            },
        );
        true
    }

    pub(crate) fn records(&self, keys: &[PrKey]) -> Vec<PullRequestRecord> {
        keys.iter()
            .filter_map(|key| self.entries.get(key).map(|entry| entry.record.clone()))
            .collect()
    }
}

/// When an entry is next due after a successful fetch in `state`.
pub(crate) fn ttl(state: PullRequestState) -> Duration {
    if state.is_active() {
        ACTIVE_TTL
    } else {
        SETTLED_TTL
    }
}

pub(crate) fn backoff(failures: u32) -> Duration {
    let step = (failures.max(1) as usize - 1).min(BACKOFF_SECS.len() - 1);
    Duration::from_secs(BACKOFF_SECS[step])
}

pub(crate) fn placeholder(key: &PrKey) -> PullRequestRecord {
    PullRequestRecord {
        host: key.host.clone(),
        repo: key.repo_slug(),
        number: key.number,
        url: key.url(),
        ..PullRequestRecord::default()
    }
}
