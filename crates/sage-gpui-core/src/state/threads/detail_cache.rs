//! Host-qualified on-demand outcome detail cache and generation-gated loader state (`#1397`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use gpui::Task;
use sage_host_protocol::id::HostId;

use super::{MAX_THREADS, MAX_THREADS_PER_CALL, ThreadKey, ThreadSummary};

pub(super) struct ThreadEntry {
    pub(super) project_id: String,
    pub(super) summary: Option<Arc<ThreadSummary>>,
    pub(super) error: Option<String>,
    pub(super) loaded_at: Option<Instant>,
    pub(super) stale: bool,
    pub(super) last_use: u64,
}

impl ThreadEntry {
    pub(super) fn estimated_bytes(&self) -> usize {
        let base = std::mem::size_of::<Self>()
            + self.project_id.capacity()
            + self.error.as_ref().map_or(0, String::capacity);
        let summary = self.summary.as_ref().map_or(0, |s| s.estimated_bytes());
        base + summary
    }
}

#[derive(Default)]
pub(super) struct DetailCache {
    pub(super) entries: HashMap<ThreadKey, ThreadEntry>,
    pub(super) wanted: HashSet<ThreadKey>,
    pub(super) uses: u64,
    pub(super) revision: u64,
    pub(super) load: Option<Task<()>>,
    pub(super) changed_during_load: HashSet<String>,
    pub(super) wait: Option<Task<()>>,
    pub(super) detail_generation: u64,
    pub(super) active_detail_target: Option<ThreadKey>,
    pub(super) detail_load: Option<Task<()>>,
    pub(super) detail_fetch_count: u64,
}

impl DetailCache {
    pub(super) fn mark_chat_stale(&mut self, chat_id: &str) {
        if self.load.is_some() || self.detail_load.is_some() {
            self.changed_during_load.insert(chat_id.to_owned());
        }
        for (key, entry) in &mut self.entries {
            entry.stale |= key.thread_id == chat_id
                || entry
                    .summary
                    .as_ref()
                    .is_some_and(|summary| summary.chat_ids.iter().any(|id| id == chat_id));
        }
    }

    pub(super) fn mark_all_stale(&mut self) {
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
    }

    pub(super) fn mark_host_stale(&mut self, host_id: HostId) {
        for (key, entry) in &mut self.entries {
            if key.host_id == host_id {
                entry.stale = true;
            }
        }
    }

    pub(super) fn forget_host(&mut self, host_id: HostId) {
        self.entries.retain(|key, _| key.host_id != host_id);
        self.wanted.retain(|key| key.host_id != host_id);
        if self
            .active_detail_target
            .as_ref()
            .is_some_and(|key| key.host_id == host_id)
        {
            self.cancel_active_detail();
        }
    }

    pub(super) fn cancel_active_detail(&mut self) -> u64 {
        self.detail_generation = self.detail_generation.wrapping_add(1);
        self.active_detail_target = None;
        self.detail_load = None;
        self.detail_generation
    }

    pub(super) fn begin_active_detail(&mut self, key: ThreadKey, project_id: &str) -> (u64, bool) {
        if self.active_detail_target.as_ref() == Some(&key)
            && self.detail_load.is_some()
            && self
                .entries
                .get(&key)
                .is_some_and(|e| !e.stale && e.project_id == project_id)
        {
            return (self.detail_generation, false);
        }
        self.detail_generation = self.detail_generation.wrapping_add(1);
        let generation = self.detail_generation;
        self.active_detail_target = Some(key.clone());
        self.detail_load = None;
        self.uses += 1;
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| ThreadEntry {
                project_id: project_id.to_owned(),
                summary: None,
                error: None,
                loaded_at: None,
                stale: true,
                last_use: 0,
            });
        entry.last_use = self.uses;
        if entry.project_id != project_id {
            project_id.clone_into(&mut entry.project_id);
            entry.stale = true;
        }
        let needs_fetch = entry.stale || (entry.summary.is_none() && entry.error.is_none());
        if needs_fetch {
            entry.stale = false;
            self.wanted.remove(&key);
            self.detail_fetch_count += 1;
        }
        self.evict_excess();
        (generation, needs_fetch)
    }

    pub(super) fn apply_active_detail(
        &mut self,
        key: &ThreadKey,
        generation: u64,
        loaded: Result<Option<ThreadSummary>, String>,
    ) -> bool {
        if self.detail_generation != generation || self.active_detail_target.as_ref() != Some(key) {
            return false;
        }
        self.detail_load = None;
        self.apply_entry(key, loaded)
    }

    pub(super) fn want<'a>(
        &mut self,
        threads: impl IntoIterator<Item = (HostId, &'a str, &'a str)>,
    ) {
        for (host_id, project_id, thread_id) in threads.into_iter().take(MAX_THREADS_PER_CALL) {
            let key = ThreadKey::new(host_id, thread_id);
            self.uses += 1;
            let entry = self
                .entries
                .entry(key.clone())
                .or_insert_with(|| ThreadEntry {
                    project_id: project_id.to_owned(),
                    summary: None,
                    error: None,
                    loaded_at: None,
                    stale: true,
                    last_use: 0,
                });
            entry.last_use = self.uses;
            if entry.project_id != project_id {
                project_id.clone_into(&mut entry.project_id);
                entry.stale = true;
            }
            if entry.stale {
                self.wanted.insert(key);
            }
        }
        self.evict_excess();
    }

    fn evict_excess(&mut self) {
        if self.entries.len() > MAX_THREADS {
            let mut uses: Vec<u64> = self.entries.values().map(|entry| entry.last_use).collect();
            uses.sort_unstable_by(|a, b| b.cmp(a));
            let oldest_kept = uses[MAX_THREADS - 1];
            self.entries
                .retain(|_, entry| entry.last_use >= oldest_kept);
            self.wanted.retain(|key| self.entries.contains_key(key));
        }
    }

    pub(super) fn next_wanted(&self) -> Option<ThreadKey> {
        self.wanted
            .iter()
            .filter_map(|key| self.entries.get_key_value(key))
            .min_by_key(|(_, entry)| (entry.loaded_at, entry.last_use))
            .map(|(key, _)| key.clone())
    }

    pub(super) fn apply_background(
        &mut self,
        key: &ThreadKey,
        loaded: Result<Option<ThreadSummary>, String>,
    ) -> bool {
        self.load = None;
        self.apply_entry(key, loaded)
    }

    fn apply_entry(
        &mut self,
        key: &ThreadKey,
        loaded: Result<Option<ThreadSummary>, String>,
    ) -> bool {
        let changed_chats = std::mem::take(&mut self.changed_during_load);
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        if let Ok(Some(summary)) = &loaded
            && summary.chat_ids.iter().any(|id| changed_chats.contains(id))
        {
            entry.stale = true;
            self.wanted.insert(key.clone());
        }
        let (summary, error) = match loaded {
            Ok(summary) => (summary.map(Arc::new), None),
            Err(error) => {
                entry.stale = true;
                (entry.summary.clone(), Some(error))
            }
        };
        let changed = entry.summary != summary || entry.error != error;
        (entry.summary, entry.error) = (summary, error);
        self.revision += u64::from(changed);
        changed
    }

    pub(super) fn estimated_bytes(&self) -> usize {
        self.entries
            .values()
            .map(ThreadEntry::estimated_bytes)
            .sum()
    }

    pub(super) fn active_job_count(&self) -> usize {
        usize::from(self.load.is_some())
            + usize::from(self.detail_load.is_some())
            + usize::from(self.wait.is_some())
    }
}
