//! The pull-request registry: one entry per [`PrKey`] however many chats
//! link it, the links themselves, the subscribed branch, and when each entry
//! is next due (open/draft/unknown 2 min, merged/closed and not-found 24 h,
//! failures back off 1 → 15 min, a rate limit until its reset).

use std::{
    collections::HashMap,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

use sage_workbench_store::{PullRequestRecord, PullRequestState};
use tokio::sync::Semaphore;

use crate::{
    Inner, RepoStateEvent,
    forge::{PrKey, RemoteIdentity},
};

const MAX_ENTRIES: usize = 256;
pub(crate) const MAX_LINKS_PER_CHAT: usize = 64;
pub(crate) const MAX_LINKED_CHATS: usize = 512;
pub(crate) const MAX_URLS_PER_LINK: usize = 8;
const MAX_GH_PROCESSES: usize = 2;
const ACTIVE_TTL: Duration = Duration::from_secs(120);
const SETTLED_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const BACKOFF_SECS: [u64; 5] = [60, 120, 240, 480, 900];
pub(crate) const TICK: Duration = Duration::from_secs(60);
pub(crate) const MAX_BATCHES_PER_TICK: usize = 4;

pub(crate) struct PrEntry {
    pub(crate) record: PullRequestRecord,
    pub(crate) due: Instant,
    pub(crate) failures: u32,
    pub(crate) in_flight: bool,
}

/// The current branch of one project, while a surface shows its pull requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BranchTarget {
    pub(crate) project_id: String,
    pub(crate) remote: RemoteIdentity,
    pub(crate) branch: String,
}

#[derive(Default)]
pub(crate) struct PrState {
    pub(crate) entries: HashMap<PrKey, PrEntry>,
    pub(crate) links: HashMap<String, Vec<PrKey>>,
    pub(crate) branch: Option<BranchTarget>,
    pub(crate) branch_keys: Vec<PrKey>,
    pub(crate) branch_due: Option<Instant>,
    pub(crate) branch_in_flight: bool,
    /// Bumped by every subscribe call so a late resolution cannot resurrect
    /// an unsubscribed or superseded branch.
    pub(crate) branch_sub_gen: u64,
}

pub(crate) struct PrRegistry {
    state: Mutex<PrState>,
    pub(crate) gh_slots: Semaphore,
    pub(crate) focused: AtomicBool,
}

impl Default for PrRegistry {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            gh_slots: Semaphore::new(MAX_GH_PROCESSES),
            focused: AtomicBool::new(true),
        }
    }
}

impl PrRegistry {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, PrState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl PrState {
    pub(crate) fn is_linked(&self, key: &PrKey) -> bool {
        self.links.values().any(|keys| keys.contains(key))
    }

    /// Adds an entry, evicting an unlinked one when full. Linked entries stay.
    /// Returns whether `key` is present in `entries` after the call.
    pub(crate) fn admit(&mut self, key: PrKey, record: PullRequestRecord, due: Instant) -> bool {
        if self.entries.contains_key(&key) {
            return true;
        }
        if self.entries.len() >= MAX_ENTRIES {
            let evict = self
                .entries
                .keys()
                .find(|k| {
                    !self.links.values().any(|keys| keys.contains(k))
                        && !self.branch_keys.contains(k)
                })
                .cloned();
            match evict {
                Some(evict) => {
                    self.entries.remove(&evict);
                }
                None => return false,
            }
        }
        self.entries.insert(
            key,
            PrEntry {
                record,
                due,
                failures: 0,
                in_flight: false,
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

pub(crate) fn restore(inner: &Inner, rows: Vec<(String, PullRequestRecord)>) {
    let now = Instant::now();
    let mut state = inner.prs.lock();
    for (chat_id, record) in rows {
        let Some(key) = PrKey::from_parts(&record.host, &record.repo, record.number) else {
            continue;
        };
        if !state.links.contains_key(&chat_id) && state.links.len() >= MAX_LINKED_CHATS {
            continue;
        }
        if state
            .links
            .get(&chat_id)
            .is_some_and(|links| links.len() >= MAX_LINKS_PER_CHAT || links.contains(&key))
        {
            continue;
        }
        if !state.admit(key.clone(), record, now) {
            continue;
        }
        state.links.entry(chat_id).or_default().push(key);
    }
    drop(state);
    inner.emit(RepoStateEvent::PullRequestsChanged);
}
