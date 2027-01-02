//! Host-qualified indexed storage and incremental delta engine for `ThreadList` (`#1395`, `#1396`, `#1398`).

#[path = "list_index_listed.rs"]
mod listed;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_store::ThreadMember;
use sage_host_protocol::id::HostId;
use sage_workbench_store::CrossHostSideThread;

use super::super::cross_host::{CrossHostLinkIndex, fold_cross_host_rows};
use super::super::row::{ThreadKey, ThreadRow, thread_row_sort_cmp};

const MAX_INCREMENTAL_REPOSITIONS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ThreadListChange {
    #[default]
    None,
    /// Only row badges/metadata changed for these keys; visible order and row set are unchanged.
    InPlace(Vec<ThreadKey>),
    /// A small subset of rows changed sort position without a full list sort.
    Reordered(Vec<ThreadKey>),
    /// Full structural change (initial hydration, pagination, host switch, or cross-host links).
    Full,
}

#[derive(Default)]
pub(super) struct ThreadListIndex {
    raw_rows: Vec<Arc<ThreadRow>>,
    raw_by_key: HashMap<ThreadKey, usize>,
    chat_to_raw: HashMap<String, Vec<ThreadKey>>,
    cross_host_links: Vec<CrossHostSideThread>,
    link_index: CrossHostLinkIndex,
    links_loaded: bool,
    rows: Vec<Arc<ThreadRow>>,
    row_pos: HashMap<ThreadKey, usize>,
    chat_to_rows: HashMap<String, Vec<ThreadKey>>,
    revision: u64,
    last_change: ThreadListChange,
    sort_count: u64,
    last_rows_visited: usize,
}

impl ThreadListIndex {
    pub(super) fn rows(&self) -> &[Arc<ThreadRow>] {
        &self.rows
    }

    pub(super) fn raw_rows(&self) -> &[Arc<ThreadRow>] {
        &self.raw_rows
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn last_change(&self) -> &ThreadListChange {
        &self.last_change
    }

    pub(super) const fn sort_count(&self) -> u64 {
        self.sort_count
    }

    pub(super) const fn last_rows_visited(&self) -> usize {
        self.last_rows_visited
    }

    pub(super) const fn links_loaded(&self) -> bool {
        self.links_loaded
    }

    pub(super) fn has_cross_host_link(&self, chat_id: &str) -> bool {
        self.link_index.has_link(chat_id)
    }

    pub(super) fn child_parent_ids(&self) -> HashMap<String, String> {
        self.link_index.child_parent_ids()
    }

    pub(super) fn row_by_key(&self, key: &ThreadKey) -> Option<&Arc<ThreadRow>> {
        let &pos = self.row_pos.get(key)?;
        self.rows.get(pos)
    }

    pub(super) fn row_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        let keys = self.chat_to_rows.get(chat_id)?;
        let key = keys
            .iter()
            .find(|k| k.host_id == HostId::Local)
            .or_else(|| keys.first())?;
        self.row_by_key(key)
    }

    pub(super) fn row_of_chat_on_host(
        &self,
        host_id: HostId,
        chat_id: &str,
    ) -> Option<&Arc<ThreadRow>> {
        let keys = self.chat_to_rows.get(chat_id)?;
        let key = keys.iter().find(|k| k.host_id == host_id)?;
        self.row_by_key(key)
    }

    pub(super) fn raw_keys_for_chat(&self, chat_id: &str) -> Vec<ThreadKey> {
        self.chat_to_raw.get(chat_id).cloned().unwrap_or_default()
    }

    pub(super) fn folded_keys_for_chat(&self, chat_id: &str) -> Vec<ThreadKey> {
        self.chat_to_rows.get(chat_id).cloned().unwrap_or_default()
    }

    pub(super) fn estimated_bytes(&self) -> usize {
        self.raw_rows
            .iter()
            .map(|r| std::mem::size_of::<Arc<ThreadRow>>() + r.estimated_bytes())
            .sum()
    }

    pub(super) fn add_side_chat(
        &mut self,
        opened_from: &str,
        chat_id: &str,
        drafts: &HashSet<String>,
    ) {
        let Some(key) = self
            .chat_to_raw
            .get(opened_from)
            .and_then(|keys| keys.first())
            .cloned()
        else {
            return;
        };
        let Some(&raw_idx) = self.raw_by_key.get(&key) else {
            return;
        };
        Arc::make_mut(&mut self.raw_rows[raw_idx]).add_side_chat(chat_id.to_owned(), String::new());
        register_chat_key(&mut self.chat_to_raw, chat_id, &key);
        if !self.link_index.has_link(&key.thread_id)
            && let Some(&pos) = self.row_pos.get(&key)
        {
            self.rows[pos] = Arc::clone(&self.raw_rows[raw_idx]);
            register_chat_key(&mut self.chat_to_rows, chat_id, &key);
            self.revision += 1;
            self.last_change = ThreadListChange::InPlace(vec![key]);
            self.last_rows_visited = 1;
            return;
        }
        self.rebuild_rows(drafts);
    }

    pub(super) fn mark_chat(
        &mut self,
        host_id: Option<HostId>,
        chat_id: &str,
        unread: bool,
        drafts: &HashSet<String>,
    ) -> bool {
        let candidates = self.raw_keys_for_chat(chat_id);
        let mut affected = Vec::new();
        let mut any_linked = false;
        let mut visited = 0usize;
        for key in candidates {
            if host_id.is_some_and(|want| want != key.host_id) {
                continue;
            }
            let Some(&raw_idx) = self.raw_by_key.get(&key) else {
                continue;
            };
            visited += 1;
            if Arc::make_mut(&mut self.raw_rows[raw_idx]).mark_chat(chat_id, unread) {
                any_linked |= self.link_index.has_link(&key.thread_id);
                affected.push(key);
            }
        }
        self.last_rows_visited = visited;
        if affected.is_empty() {
            return false;
        }
        self.apply_in_place_or_rebuild(affected, any_linked, drafts)
    }

    pub(super) fn flip_pin(
        &mut self,
        host_id: Option<HostId>,
        thread_id: &str,
        drafts: &HashSet<String>,
    ) -> bool {
        let candidates: Vec<ThreadKey> = match host_id {
            Some(hid) => {
                let key = ThreadKey::new(hid, thread_id);
                self.raw_by_key
                    .contains_key(&key)
                    .then_some(key)
                    .into_iter()
                    .collect()
            }
            None => self
                .raw_keys_for_chat(thread_id)
                .into_iter()
                .filter(|k| k.thread_id == thread_id)
                .collect(),
        };
        if candidates.is_empty() {
            self.last_rows_visited = 0;
            return false;
        }
        let mut any_linked = false;
        for key in &candidates {
            if let Some(&raw_idx) = self.raw_by_key.get(key) {
                let thread = &mut Arc::make_mut(&mut self.raw_rows[raw_idx]).thread;
                thread.pinned = !thread.pinned;
                any_linked |= self.link_index.has_link(&key.thread_id);
            }
        }
        self.last_rows_visited = candidates.len();
        self.apply_in_place_or_rebuild(candidates, any_linked, drafts)
    }

    fn apply_in_place_or_rebuild(
        &mut self,
        affected: Vec<ThreadKey>,
        any_linked: bool,
        drafts: &HashSet<String>,
    ) -> bool {
        if any_linked {
            return self.rebuild_rows(drafts);
        }
        for key in &affected {
            if let (Some(&raw_idx), Some(&pos)) = (self.raw_by_key.get(key), self.row_pos.get(key))
            {
                self.rows[pos] = Arc::clone(&self.raw_rows[raw_idx]);
            }
        }
        self.revision += 1;
        self.last_change = ThreadListChange::InPlace(affected);
        true
    }

    pub(super) fn apply_members(
        &mut self,
        host_id: HostId,
        members: Vec<ThreadMember>,
        unread: &HashSet<String>,
        drafts: &HashSet<String>,
    ) -> bool {
        let mut by_thread: HashMap<String, Vec<ThreadMember>> = HashMap::new();
        for member in members {
            by_thread
                .entry(member.thread_id.clone())
                .or_default()
                .push(member);
        }
        self.last_rows_visited = by_thread.len();
        let mut affected = Vec::new();
        let mut repositioned = Vec::new();
        let mut any_linked = false;
        for (thread_id, group) in by_thread {
            let key = ThreadKey::new(host_id, thread_id);
            let Some(&raw_idx) = self.raw_by_key.get(&key) else {
                continue;
            };
            let prev = &self.raw_rows[raw_idx];
            let next = prev.with_members(&group, unread);
            if next == **prev {
                continue;
            }
            let order_changed = next.settled_at != prev.settled_at;
            if next.chat_ids != prev.chat_ids {
                update_chat_index(&mut self.chat_to_raw, &key, &prev.chat_ids, &next.chat_ids);
            }
            self.raw_rows[raw_idx] = Arc::new(next);
            any_linked |= self.link_index.has_link(&key.thread_id);
            affected.push(key.clone());
            if order_changed {
                repositioned.push(key);
            }
        }
        if affected.is_empty() {
            return false;
        }
        self.apply_incremental_deltas(affected, repositioned, any_linked, drafts)
    }

    fn apply_incremental_deltas(
        &mut self,
        affected: Vec<ThreadKey>,
        repositioned: Vec<ThreadKey>,
        any_linked: bool,
        drafts: &HashSet<String>,
    ) -> bool {
        if any_linked || repositioned.len() > MAX_INCREMENTAL_REPOSITIONS {
            return self.rebuild_rows(drafts);
        }
        let repo_set: HashSet<&ThreadKey> = repositioned.iter().collect();
        for key in &affected {
            if repo_set.contains(key) {
                continue;
            }
            if let (Some(&raw_idx), Some(&pos)) = (self.raw_by_key.get(key), self.row_pos.get(key))
            {
                let next_row = &self.raw_rows[raw_idx];
                if self.rows[pos].chat_ids != next_row.chat_ids {
                    let old_chats = self.rows[pos].chat_ids.clone();
                    update_chat_index(&mut self.chat_to_rows, key, &old_chats, &next_row.chat_ids);
                }
                self.rows[pos] = Arc::clone(next_row);
            }
        }
        if repositioned.is_empty() {
            self.revision += 1;
            self.last_change = ThreadListChange::InPlace(affected);
            return true;
        }
        for key in &repositioned {
            let (Some(&raw_idx), Some(&old_pos)) =
                (self.raw_by_key.get(key), self.row_pos.get(key))
            else {
                return self.rebuild_rows(drafts);
            };
            let next_row = Arc::clone(&self.raw_rows[raw_idx]);
            let old_row = self.rows.remove(old_pos);
            if old_row.chat_ids != next_row.chat_ids {
                update_chat_index(
                    &mut self.chat_to_rows,
                    key,
                    &old_row.chat_ids,
                    &next_row.chat_ids,
                );
            }
            let new_pos = self
                .rows
                .binary_search_by(|probe| thread_row_sort_cmp(probe, &next_row))
                .unwrap_or_else(|idx| idx);
            self.rows.insert(new_pos, next_row);
            let lo = old_pos.min(new_pos);
            let hi = old_pos.max(new_pos).min(self.rows.len().saturating_sub(1));
            for idx in lo..=hi {
                self.row_pos.insert(self.rows[idx].key(), idx);
            }
        }
        self.revision += 1;
        self.last_change = ThreadListChange::Reordered(affected);
        true
    }

    fn rebuild_raw_indexes(&mut self) {
        self.raw_by_key.clear();
        self.chat_to_raw.clear();
        for (idx, row) in self.raw_rows.iter().enumerate() {
            let key = row.key();
            self.raw_by_key.insert(key.clone(), idx);
            for chat_id in &row.chat_ids {
                register_chat_key(&mut self.chat_to_raw, chat_id, &key);
            }
        }
    }

    pub(super) fn rebuild_rows(&mut self, drafts: &HashSet<String>) -> bool {
        let mut rows = fold_cross_host_rows(&self.raw_rows, &self.cross_host_links, drafts);
        self.last_rows_visited = rows.len();
        if !rows.is_sorted_by(|a, b| thread_row_sort_cmp(a, b).is_le()) {
            rows.sort_by(|a, b| thread_row_sort_cmp(a, b));
            self.sort_count += 1;
        }
        let changed = rows != self.rows;
        if changed {
            self.rows = rows;
            self.row_pos.clear();
            self.chat_to_rows.clear();
            for (idx, row) in self.rows.iter().enumerate() {
                let key = row.key();
                self.row_pos.insert(key.clone(), idx);
                for chat_id in &row.chat_ids {
                    register_chat_key(&mut self.chat_to_rows, chat_id, &key);
                }
            }
            self.revision += 1;
            self.last_change = ThreadListChange::Full;
        }
        changed
    }
}

fn register_chat_key(map: &mut HashMap<String, Vec<ThreadKey>>, chat_id: &str, key: &ThreadKey) {
    let entry = map.entry(chat_id.to_owned()).or_default();
    if !entry.contains(key) {
        entry.push(key.clone());
    }
}

fn update_chat_index(
    map: &mut HashMap<String, Vec<ThreadKey>>,
    key: &ThreadKey,
    old_chats: &[String],
    new_chats: &[String],
) {
    for chat_id in old_chats {
        if !new_chats.contains(chat_id)
            && let Some(keys) = map.get_mut(chat_id)
        {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                map.remove(chat_id);
            }
        }
    }
    for chat_id in new_chats {
        if !old_chats.contains(chat_id) {
            register_chat_key(map, chat_id, key);
        }
    }
}
