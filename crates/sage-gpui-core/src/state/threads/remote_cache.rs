//! Cross-host byte-bounded LRU cache for remembered remote thread rows (`#1398`).

use std::collections::HashMap;
use std::ops::Index;
use std::sync::Arc;

use sage_host_protocol::id::{HostId, HostInstanceId};

use super::ThreadRow;

/// Strict aggregate in-memory byte cap across all inactive remote hosts' cached thread rows (`#1398`).
pub const MAX_CACHED_REMOTE_THREAD_BYTES: usize = 4 * 1024 * 1024;
/// Per-host row cap matching `settings_store::MAX_KEPT_THREADS`.
const MAX_CACHED_ROWS_PER_HOST: usize = 500;

struct CachedHostEntry {
    rows: Vec<Arc<ThreadRow>>,
    bytes: usize,
    last_used_seq: u64,
    evicted: bool,
}

pub struct RemoteThreadCache {
    entries: HashMap<HostInstanceId, CachedHostEntry>,
    total_bytes: usize,
    budget_bytes: usize,
    access_seq: u64,
    active_host: Option<HostInstanceId>,
}

impl Default for RemoteThreadCache {
    fn default() -> Self {
        Self::with_budget(MAX_CACHED_REMOTE_THREAD_BYTES)
    }
}

impl RemoteThreadCache {
    pub fn with_budget(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            budget_bytes,
            access_seq: 0,
            active_host: None,
        }
    }

    pub const fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn total_rows(&self) -> usize {
        self.entries.values().map(|e| e.rows.len()).sum()
    }

    pub fn evicted_host_count(&self) -> usize {
        self.entries.values().filter(|e| e.evicted).count()
    }

    pub fn is_evicted(&self, iid: &HostInstanceId) -> bool {
        self.entries.get(iid).is_some_and(|e| e.evicted)
    }

    pub fn set_active_host(&mut self, host_id: HostId) {
        self.active_host = host_id.instance_id();
        if let Some(iid) = self.active_host {
            self.touch(iid);
        }
    }

    pub fn touch(&mut self, iid: HostInstanceId) {
        self.access_seq = self.access_seq.wrapping_add(1);
        let seq = self.access_seq;
        if let Some(entry) = self.entries.get_mut(&iid) {
            entry.last_used_seq = seq;
        }
    }

    pub fn insert(&mut self, iid: HostInstanceId, mut rows: Vec<Arc<ThreadRow>>) {
        if rows.len() > MAX_CACHED_ROWS_PER_HOST {
            rows.truncate(MAX_CACHED_ROWS_PER_HOST);
        }
        let bytes = estimate_rows_bytes(&rows);
        self.access_seq = self.access_seq.wrapping_add(1);
        let seq = self.access_seq;
        if let Some(prev) = self.entries.insert(
            iid,
            CachedHostEntry {
                rows,
                bytes,
                last_used_seq: seq,
                evicted: false,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.enforce_budget(Some(iid));
    }

    pub fn get(&self, iid: &HostInstanceId) -> Option<&Vec<Arc<ThreadRow>>> {
        let entry = self.entries.get(iid)?;
        (!entry.evicted).then_some(&entry.rows)
    }

    pub fn contains_key(&self, iid: &HostInstanceId) -> bool {
        self.entries.contains_key(iid)
    }

    pub fn keys(&self) -> impl Iterator<Item = &HostInstanceId> {
        self.entries.keys()
    }

    pub fn values(&self) -> impl Iterator<Item = &Vec<Arc<ThreadRow>>> {
        self.entries
            .values()
            .filter(|e| !e.evicted)
            .map(|e| &e.rows)
    }

    pub fn remove(&mut self, iid: &HostInstanceId) -> Option<Vec<Arc<ThreadRow>>> {
        let entry = self.entries.remove(iid)?;
        self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        Some(entry.rows)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&HostInstanceId, &Vec<Arc<ThreadRow>>) -> bool) {
        let mut total = 0usize;
        self.entries.retain(|iid, entry| {
            let kept = keep(iid, &entry.rows);
            if kept {
                total = total.saturating_add(entry.bytes);
            }
            kept
        });
        self.total_bytes = total;
    }

    pub fn update_host_rows(
        &mut self,
        iid: HostInstanceId,
        update: impl FnOnce(&mut Vec<Arc<ThreadRow>>) -> bool,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(&iid) else {
            return false;
        };
        if entry.evicted {
            return false;
        }
        let changed = update(&mut entry.rows);
        if changed {
            let next_bytes = estimate_rows_bytes(&entry.rows);
            self.total_bytes = self
                .total_bytes
                .saturating_sub(entry.bytes)
                .saturating_add(next_bytes);
            entry.bytes = next_bytes;
            self.access_seq = self.access_seq.wrapping_add(1);
            entry.last_used_seq = self.access_seq;
            self.enforce_budget(Some(iid));
        }
        changed
    }

    pub fn mark_chat(&mut self, host_id: Option<HostId>, chat_id: &str, unread: bool) -> bool {
        let target_iid = host_id.and_then(HostId::instance_id);
        let mut changed_any = false;
        let mut bytes_delta: isize = 0;
        for (iid, entry) in &mut self.entries {
            if entry.evicted || target_iid.is_some_and(|want| want != *iid) {
                continue;
            }
            let mut host_changed = false;
            for row in &mut entry.rows {
                if row.chat_ids.iter().any(|id| id == chat_id)
                    && Arc::make_mut(row).mark_chat(chat_id, unread)
                {
                    host_changed = true;
                }
            }
            if host_changed {
                let next_bytes = estimate_rows_bytes(&entry.rows);
                bytes_delta += next_bytes as isize - entry.bytes as isize;
                entry.bytes = next_bytes;
                changed_any = true;
            }
        }
        if changed_any {
            self.total_bytes = (self.total_bytes as isize + bytes_delta).max(0) as usize;
        }
        changed_any
    }

    fn enforce_budget(&mut self, protected: Option<HostInstanceId>) {
        while self.total_bytes > self.budget_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|(iid, entry)| {
                    !entry.evicted
                        && entry.bytes > 0
                        && Some(**iid) != self.active_host
                        && Some(**iid) != protected
                })
                .min_by_key(|(_, entry)| entry.last_used_seq)
                .map(|(iid, _)| *iid);
            let Some(victim_id) = victim else {
                break;
            };
            if let Some(entry) = self.entries.get_mut(&victim_id) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
                entry.rows.clear();
                entry.rows.shrink_to_fit();
                entry.bytes = 0;
                entry.evicted = true;
            }
        }
    }
}

impl Index<&HostInstanceId> for RemoteThreadCache {
    type Output = Vec<Arc<ThreadRow>>;

    fn index(&self, index: &HostInstanceId) -> &Self::Output {
        &self.entries[index].rows
    }
}

fn estimate_rows_bytes(rows: &[Arc<ThreadRow>]) -> usize {
    rows.iter()
        .map(|row| std::mem::size_of::<Arc<ThreadRow>>() + row.estimated_bytes())
        .sum()
}
