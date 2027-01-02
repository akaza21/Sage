//! Byte-capped, scope-isolated cache of recent remote repeated-read answers,
//! Bootstrap validity tokens (`#1408`), and streaming chat page predecessors (`#1409`, `#1410`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::MeasuredChatPage;
use sage_core::sync::lock;
use sage_host_protocol::rpc::{MAX_KEPT_READS, RepeatedReadKey};
use serde_json::Value;
use uuid::Uuid;

pub(crate) const DEFAULT_PER_CLIENT_KEPT_READ_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const DEFAULT_GLOBAL_KEPT_READ_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptReadScope {
    pub(crate) guest_project: Option<String>,
    pub(crate) access_limit: Option<SessionAccessMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootstrapValidity {
    pub(crate) event_log_id: Uuid,
    pub(crate) guest_project: Option<String>,
    pub(crate) access_limit: Option<SessionAccessMode>,
    pub(crate) db_gen: u64,
    pub(crate) settings_gen: u64,
    pub(crate) catalog_gen: u64,
}

pub(crate) struct CachedTurnJson {
    pub(crate) revision: u64,
    pub(crate) updated_at: i64,
    pub(crate) terminal_at: i64,
    pub(crate) access_mode: Option<SessionAccessMode>,
    pub(crate) json: Value,
    pub(crate) estimated_bytes: usize,
}

pub(crate) struct KeptChatPagePredecessor {
    pub(crate) measured: MeasuredChatPage,
    pub(crate) cached_turn_json: HashMap<String, CachedTurnJson>,
    pub(crate) estimated_bytes: usize,
}

impl KeptChatPagePredecessor {
    pub(crate) fn new(
        measured: MeasuredChatPage,
        cached_turn_json: HashMap<String, CachedTurnJson>,
    ) -> Self {
        let turn_json_bytes: usize = cached_turn_json
            .values()
            .map(|entry| entry.estimated_bytes)
            .sum();
        let page_bytes = measured.sizes.turns_bytes.saturating_add(512);
        Self {
            measured,
            cached_turn_json,
            estimated_bytes: page_bytes.saturating_add(turn_json_bytes),
        }
    }
}

pub(crate) struct KeptRead {
    pub(crate) key: RepeatedReadKey,
    pub(crate) scope: KeptReadScope,
    pub(crate) version: u64,
    pub(crate) answer: Value,
    pub(crate) bootstrap_validity: Option<BootstrapValidity>,
    pub(crate) chat_predecessor: Option<KeptChatPagePredecessor>,
    pub(crate) estimated_bytes: usize,
}

impl KeptRead {
    pub(crate) fn new(
        key: RepeatedReadKey,
        scope: KeptReadScope,
        version: u64,
        answer: Value,
        bootstrap_validity: Option<BootstrapValidity>,
        chat_predecessor: Option<KeptChatPagePredecessor>,
    ) -> Self {
        let answer_bytes = estimate_json_bytes(&answer);
        let pred_bytes = chat_predecessor
            .as_ref()
            .map_or(0, |pred| pred.estimated_bytes);
        Self {
            key,
            scope,
            version,
            answer,
            bootstrap_validity,
            chat_predecessor,
            estimated_bytes: answer_bytes.saturating_add(pred_bytes).max(64),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeptReadsStats {
    pub total_bytes: usize,
    pub entry_count: usize,
    pub client_count: usize,
}

struct StoredEntry {
    lru_seq: u64,
    read: KeptRead,
}

struct KeptReadsInner {
    per_client_byte_cap: usize,
    global_byte_cap: usize,
    next_lru_seq: u64,
    total_bytes: usize,
    entries: HashMap<(String, RepeatedReadKey), StoredEntry>,
    client_bytes: HashMap<String, usize>,
    client_lru: HashMap<String, BTreeMap<u64, RepeatedReadKey>>,
    global_lru: BTreeMap<u64, (String, RepeatedReadKey)>,
}

impl Default for KeptReadsInner {
    fn default() -> Self {
        Self {
            per_client_byte_cap: DEFAULT_PER_CLIENT_KEPT_READ_BYTES,
            global_byte_cap: DEFAULT_GLOBAL_KEPT_READ_BYTES,
            next_lru_seq: 1,
            total_bytes: 0,
            entries: HashMap::new(),
            client_bytes: HashMap::new(),
            client_lru: HashMap::new(),
            global_lru: BTreeMap::new(),
        }
    }
}

impl KeptReadsInner {
    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_lru_seq;
        self.next_lru_seq = self.next_lru_seq.wrapping_add(1).max(1);
        seq
    }

    fn remove_entry(&mut self, client_id: &str, key: &RepeatedReadKey) -> Option<KeptRead> {
        let stored = self.entries.remove(&(client_id.to_owned(), key.clone()))?;
        self.total_bytes = self.total_bytes.saturating_sub(stored.read.estimated_bytes);
        self.global_lru.remove(&stored.lru_seq);
        if let Some(bytes) = self.client_bytes.get_mut(client_id) {
            *bytes = bytes.saturating_sub(stored.read.estimated_bytes);
            if *bytes == 0 {
                self.client_bytes.remove(client_id);
            }
        }
        if let Some(lru) = self.client_lru.get_mut(client_id) {
            lru.remove(&stored.lru_seq);
            if lru.is_empty() {
                self.client_lru.remove(client_id);
            }
        }
        Some(stored.read)
    }

    fn touch_entry(&mut self, client_id: &str, key: &RepeatedReadKey) {
        let lookup = (client_id.to_owned(), key.clone());
        let Some(old_seq) = self.entries.get(&lookup).map(|s| s.lru_seq) else {
            return;
        };
        let new_seq = self.alloc_seq();
        if let Some(stored) = self.entries.get_mut(&lookup) {
            stored.lru_seq = new_seq;
        }
        self.global_lru.remove(&old_seq);
        self.global_lru
            .insert(new_seq, (client_id.to_owned(), key.clone()));
        if let Some(lru) = self.client_lru.get_mut(client_id) {
            lru.remove(&old_seq);
            lru.insert(new_seq, key.clone());
        }
    }

    fn evict_for_client(&mut self, client_id: &str, incoming_bytes: usize) {
        loop {
            let count = self.client_lru.get(client_id).map_or(0, BTreeMap::len);
            let used = self.client_bytes.get(client_id).copied().unwrap_or(0);
            if count < MAX_KEPT_READS
                && used.saturating_add(incoming_bytes) <= self.per_client_byte_cap
            {
                break;
            }
            let Some(oldest_key) = self
                .client_lru
                .get(client_id)
                .and_then(|lru| lru.values().next().cloned())
            else {
                break;
            };
            self.remove_entry(client_id, &oldest_key);
        }
    }

    fn evict_globally(&mut self, incoming_bytes: usize) {
        while self.total_bytes.saturating_add(incoming_bytes) > self.global_byte_cap {
            let Some((client_id, key)) = self.global_lru.values().next().cloned() else {
                break;
            };
            self.remove_entry(&client_id, &key);
        }
    }
}

#[derive(Default)]
pub(crate) struct KeptReads(Mutex<KeptReadsInner>);

impl KeptReads {
    pub(crate) fn set_byte_caps(&self, per_client_bytes: usize, global_bytes: usize) {
        let mut inner = lock(&self.0);
        inner.per_client_byte_cap = per_client_bytes.max(1);
        inner.global_byte_cap = global_bytes.max(1);
        let clients: Vec<String> = inner.client_lru.keys().cloned().collect();
        for cid in clients {
            inner.evict_for_client(&cid, 0);
        }
        inner.evict_globally(0);
    }

    pub(crate) fn stats(&self) -> KeptReadsStats {
        let inner = lock(&self.0);
        KeptReadsStats {
            total_bytes: inner.total_bytes,
            entry_count: inner.entries.len(),
            client_count: inner.client_lru.len(),
        }
    }

    pub(crate) fn forget_client(&self, client_id: &str) {
        let mut inner = lock(&self.0);
        let Some(keys) = inner
            .client_lru
            .get(client_id)
            .map(|lru| lru.values().cloned().collect::<Vec<_>>())
        else {
            return;
        };
        for key in keys {
            inner.remove_entry(client_id, &key);
        }
    }

    pub(crate) fn retain_shown_chats(&self, client_id: &str, shown_chat_ids: &HashSet<String>) {
        let mut inner = lock(&self.0);
        let stale: Vec<RepeatedReadKey> = inner
            .client_lru
            .get(client_id)
            .into_iter()
            .flat_map(|lru| lru.values())
            .filter(|key| match key {
                RepeatedReadKey::LoadChatPageNewest { chat_id, .. } => {
                    !shown_chat_ids.contains(chat_id)
                }
                _ => false,
            })
            .cloned()
            .collect();
        for key in stale {
            inner.remove_entry(client_id, &key);
        }
    }

    pub(crate) fn clear_all(&self) {
        let mut inner = lock(&self.0);
        inner.entries.clear();
        inner.client_bytes.clear();
        inner.client_lru.clear();
        inner.global_lru.clear();
        inner.total_bytes = 0;
    }

    pub(crate) fn matches_bootstrap_valid(
        &self,
        client_id: &str,
        since: u64,
        validity: &BootstrapValidity,
    ) -> bool {
        let mut inner = lock(&self.0);
        let lookup = (client_id.to_owned(), RepeatedReadKey::Bootstrap);
        let matched = inner.entries.get(&lookup).is_some_and(|stored| {
            stored.read.version == since
                && stored.read.bootstrap_validity.as_ref() == Some(validity)
        });
        if matched {
            inner.touch_entry(client_id, &RepeatedReadKey::Bootstrap);
        }
        matched
    }

    pub(crate) fn take(
        &self,
        client_id: &str,
        key: &RepeatedReadKey,
        scope: &KeptReadScope,
    ) -> Option<KeptRead> {
        let mut inner = lock(&self.0);
        let read = inner.remove_entry(client_id, key)?;
        (read.scope == *scope).then_some(read)
    }

    pub(crate) fn keep(&self, client_id: &str, read: KeptRead) {
        let mut inner = lock(&self.0);
        inner.remove_entry(client_id, &read.key);
        let bytes = read.estimated_bytes;
        if bytes > inner.per_client_byte_cap || bytes > inner.global_byte_cap {
            return;
        }
        inner.evict_for_client(client_id, bytes);
        inner.evict_globally(bytes);
        if inner
            .client_bytes
            .get(client_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(bytes)
            > inner.per_client_byte_cap
            || inner.total_bytes.saturating_add(bytes) > inner.global_byte_cap
        {
            return;
        }
        let seq = inner.alloc_seq();
        let key = read.key.clone();
        inner.total_bytes = inner.total_bytes.saturating_add(bytes);
        *inner.client_bytes.entry(client_id.to_owned()).or_default() += bytes;
        inner
            .client_lru
            .entry(client_id.to_owned())
            .or_default()
            .insert(seq, key.clone());
        inner
            .global_lru
            .insert(seq, (client_id.to_owned(), key.clone()));
        inner.entries.insert(
            (client_id.to_owned(), key),
            StoredEntry { lru_seq: seq, read },
        );
    }
}

pub(crate) fn estimate_json_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 16,
        Value::String(s) => s.len().saturating_add(24),
        Value::Array(items) => items
            .iter()
            .fold(24usize, |acc, v| acc.saturating_add(estimate_json_bytes(v))),
        Value::Object(map) => map.iter().fold(32usize, |acc, (k, v)| {
            acc.saturating_add(k.len())
                .saturating_add(16)
                .saturating_add(estimate_json_bytes(v))
        }),
    }
}
