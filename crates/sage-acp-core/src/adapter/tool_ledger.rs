use std::collections::{BTreeMap, HashSet, VecDeque};

use sha2::{Digest, Sha256};

/// Default bounded capacity of the evicted-tool tombstone ring (`4,096 × 8 B = 32 KiB`).
pub const TOOL_LEDGER_TOMBSTONE_CAPACITY: usize = 4_096;

/// Outcome of inserting a new tool into [`ToolLedger`].
#[derive(Debug, PartialEq, Eq)]
pub enum ToolInsertOutcome<T> {
    /// Inserted without eviction (or updated an already-tracked tool).
    Inserted,
    /// Inserted after evicting the oldest terminal, unpinned tool. Callers
    /// may settle diffs or flush summaries from the returned entry before
    /// dropping it.
    Evicted { id: String, value: T },
    /// Every tracked slot is currently active or pinned (for example pending
    /// permission, elicitation, or unsettled diff). The new tool's id is
    /// tombstoned so follow-up updates degrade to `IgnoredLate` instead of
    /// tearing down the session.
    ActiveCapReached,
}

/// Outcome of looking up a tool id in [`ToolLedger`].
#[derive(Debug, PartialEq, Eq)]
pub enum ToolLookup<T> {
    Present(T),
    /// Previously tracked and evicted (or refused at the active cap): callers
    /// should treat late updates as `IgnoredLate` rather than fatal orphan or
    /// terminal-conflict errors.
    Tombstoned,
    Unknown,
}

#[derive(Debug)]
struct LedgerEntry<T> {
    value: T,
    seq: u64,
    terminal: bool,
    pinned: bool,
}

/// Bounded per-turn tool ledger with insertion-sequence LRU eviction of
/// terminal unpinned tools and a fixed-size 8-byte hash tombstone ring.
#[derive(Debug)]
pub struct ToolLedger<T> {
    entries: BTreeMap<String, LedgerEntry<T>>,
    max_entries: usize,
    next_seq: u64,
    tombstones_order: VecDeque<u64>,
    tombstones_set: HashSet<u64>,
    tombstone_capacity: usize,
}

impl<T> ToolLedger<T> {
    pub fn new(max_entries: usize) -> Self {
        Self::with_tombstone_capacity(max_entries, TOOL_LEDGER_TOMBSTONE_CAPACITY)
    }

    pub fn with_tombstone_capacity(max_entries: usize, tombstone_capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            max_entries,
            next_seq: 0,
            tombstones_order: VecDeque::new(),
            tombstones_set: HashSet::new(),
            tombstone_capacity,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn tombstone_len(&self) -> usize {
        self.tombstones_order.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.next_seq = 0;
        self.tombstones_order.clear();
        self.tombstones_set.clear();
    }

    pub fn lookup(&self, id: &str) -> ToolLookup<&T> {
        if let Some(entry) = self.entries.get(id) {
            ToolLookup::Present(&entry.value)
        } else if self.is_tombstoned(id) {
            ToolLookup::Tombstoned
        } else {
            ToolLookup::Unknown
        }
    }

    pub fn lookup_mut(&mut self, id: &str) -> ToolLookup<&mut T> {
        if let Some(entry) = self.entries.get_mut(id) {
            ToolLookup::Present(&mut entry.value)
        } else if self.tombstones_set.contains(&hash_id(id)) {
            ToolLookup::Tombstoned
        } else {
            ToolLookup::Unknown
        }
    }

    pub fn is_tombstoned(&self, id: &str) -> bool {
        self.tombstones_set.contains(&hash_id(id))
    }

    pub fn contains_key(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    pub fn get(&self, id: &str) -> Option<&T> {
        self.entries.get(id).map(|entry| &entry.value)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut T> {
        self.entries.get_mut(id).map(|entry| &mut entry.value)
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.entries.values().map(|entry| &entry.value)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.entries.values_mut().map(|entry| &mut entry.value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.entries
            .iter()
            .map(|(key, entry)| (key.as_str(), &entry.value))
    }

    /// Inserts a new active tool (or replaces an existing one). When full,
    /// evicts the oldest terminal, unpinned tool by insertion sequence. If
    /// every tracked tool is active or pinned, tombstones `id` and returns
    /// [`ToolInsertOutcome::ActiveCapReached`] without modifying existing tools.
    pub fn insert(&mut self, id: String, value: T) -> ToolInsertOutcome<T> {
        if let Some(existing) = self.entries.get_mut(&id) {
            existing.value = value;
            return ToolInsertOutcome::Inserted;
        }
        let evicted = if self.entries.len() >= self.max_entries {
            let Some(victim) = self.evict_oldest_terminal() else {
                self.record_tombstone(&id);
                return ToolInsertOutcome::ActiveCapReached;
            };
            Some(victim)
        } else {
            None
        };
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.entries.insert(
            id,
            LedgerEntry {
                value,
                seq,
                terminal: false,
                pinned: false,
            },
        );
        match evicted {
            Some((evicted_id, evicted_value)) => ToolInsertOutcome::Evicted {
                id: evicted_id,
                value: evicted_value,
            },
            None => ToolInsertOutcome::Inserted,
        }
    }

    pub fn mark_terminal(&mut self, id: &str) -> bool {
        let Some(entry) = self.entries.get_mut(id) else {
            return false;
        };
        entry.terminal = true;
        true
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> bool {
        let Some(entry) = self.entries.get_mut(id) else {
            return false;
        };
        entry.pinned = pinned;
        true
    }

    pub fn is_terminal(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| entry.terminal)
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| entry.pinned)
    }

    /// Evicts the oldest terminal, unpinned tool by insertion sequence and
    /// records its tombstone hash. Useful for byte-budget trimming without
    /// ever dropping in-flight running tools.
    pub fn evict_oldest_terminal(&mut self) -> Option<(String, T)> {
        let victim_key = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.terminal && !entry.pinned)
            .min_by_key(|(_, entry)| entry.seq)
            .map(|(key, _)| key.clone())?;
        let removed = self.entries.remove(&victim_key)?;
        self.record_tombstone(&victim_key);
        Some((victim_key, removed.value))
    }

    pub fn remove(&mut self, id: &str) -> Option<T> {
        let removed = self.entries.remove(id)?;
        self.record_tombstone(id);
        Some(removed.value)
    }

    fn record_tombstone(&mut self, id: &str) {
        if self.tombstone_capacity == 0 {
            return;
        }
        let hash = hash_id(id);
        if self.tombstones_set.contains(&hash) {
            return;
        }
        if self.tombstones_order.len() >= self.tombstone_capacity
            && let Some(oldest) = self.tombstones_order.pop_front()
        {
            self.tombstones_set.remove(&oldest);
        }
        self.tombstones_order.push_back(hash);
        self.tombstones_set.insert(hash);
    }
}

fn hash_id(id: &str) -> u64 {
    let digest = Sha256::digest(id.as_bytes());
    u64::from_le_bytes(digest[..8].try_into().expect("sha256 has >= 8 bytes"))
}
