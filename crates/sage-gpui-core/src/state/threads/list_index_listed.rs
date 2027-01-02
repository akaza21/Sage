//! Listed-page ingestion, targeted missing-ID removal, and cross-host link mutations for `ThreadListIndex`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_store::ListedThread;
use sage_host_protocol::id::HostId;
use sage_workbench_store::CrossHostSideThread;

use super::ThreadListIndex;
use crate::state::threads::cross_host::{host_id_to_key, upsert_cross_host_link_and_row};
use crate::state::threads::row::{ThreadKey, ThreadRow};

impl ThreadListIndex {
    pub(in super::super) fn apply_kept(
        &mut self,
        read_now: &[HostId],
        kept: Vec<Arc<ThreadRow>>,
        drafts: &HashSet<String>,
    ) -> bool {
        self.raw_rows.retain(|row| read_now.contains(&row.host_id));
        self.raw_rows.extend(kept);
        self.rebuild_raw_indexes();
        self.rebuild_rows(drafts)
    }

    pub(in super::super) fn apply_listed_page(
        &mut self,
        host_id: HostId,
        only: Option<&[String]>,
        missing_ids: &[String],
        listed: Vec<ListedThread>,
        append_page: bool,
        drafts: &HashSet<String>,
    ) -> bool {
        if let Some(requested) = only {
            return self.apply_targeted_listed(host_id, requested, missing_ids, listed, drafts);
        }
        if append_page {
            let mut changed = false;
            for thread in listed {
                let key = ThreadKey::new(host_id, thread.thread_id.clone());
                if let Some(&raw_idx) = self.raw_by_key.get(&key) {
                    let next = self.raw_rows[raw_idx].relisted(thread);
                    if next != *self.raw_rows[raw_idx] {
                        self.raw_rows[raw_idx] = Arc::new(next);
                        changed = true;
                    }
                } else {
                    self.raw_rows
                        .push(Arc::new(ThreadRow::unloaded_for_host(host_id, thread)));
                    changed = true;
                }
            }
            if !changed {
                return false;
            }
            self.rebuild_raw_indexes();
            return self.rebuild_rows(drafts);
        }
        let mut known: HashMap<String, Arc<ThreadRow>> = HashMap::new();
        let mut others: Vec<Arc<ThreadRow>> = Vec::with_capacity(self.raw_rows.len());
        for row in self.raw_rows.drain(..) {
            if row.host_id == host_id {
                known.insert(row.thread.thread_id.clone(), row);
            } else {
                others.push(row);
            }
        }
        others.extend(listed.into_iter().map(|thread| {
            Arc::new(match known.get(&thread.thread_id) {
                Some(row) => row.relisted(thread),
                None => ThreadRow::unloaded_for_host(host_id, thread),
            })
        }));
        self.raw_rows = others;
        self.rebuild_raw_indexes();
        self.rebuild_rows(drafts)
    }

    fn apply_targeted_listed(
        &mut self,
        host_id: HostId,
        requested: &[String],
        missing_ids: &[String],
        listed: Vec<ListedThread>,
        drafts: &HashSet<String>,
    ) -> bool {
        let returned: HashSet<&str> = listed.iter().map(|t| t.thread_id.as_str()).collect();
        let mut to_remove: HashSet<&str> = missing_ids.iter().map(String::as_str).collect();
        for id in requested {
            if !returned.contains(id.as_str()) {
                to_remove.insert(id.as_str());
            }
        }
        let mut removed = false;
        if !to_remove.is_empty() {
            let before = self.raw_rows.len();
            self.raw_rows.retain(|row| {
                !(row.host_id == host_id && to_remove.contains(row.thread.thread_id.as_str()))
            });
            removed = self.raw_rows.len() != before;
            if removed {
                self.rebuild_raw_indexes();
            }
        }
        let mut inserted = false;
        let mut affected = Vec::new();
        let mut repositioned = Vec::new();
        let mut any_linked = false;
        self.last_rows_visited = listed.len();
        for thread in listed {
            let key = ThreadKey::new(host_id, thread.thread_id.clone());
            any_linked |= self.link_index.has_link(&key.thread_id);
            if let Some(&raw_idx) = self.raw_by_key.get(&key) {
                let prev = &self.raw_rows[raw_idx];
                let next = prev.relisted(thread);
                if next != **prev {
                    let order_changed = next.settled_at != prev.settled_at;
                    self.raw_rows[raw_idx] = Arc::new(next);
                    affected.push(key.clone());
                    if order_changed {
                        repositioned.push(key);
                    }
                }
            } else {
                self.raw_rows
                    .push(Arc::new(ThreadRow::unloaded_for_host(host_id, thread)));
                inserted = true;
            }
        }
        if removed || inserted {
            self.rebuild_raw_indexes();
            return self.rebuild_rows(drafts);
        }
        if affected.is_empty() {
            return false;
        }
        self.apply_incremental_deltas(affected, repositioned, any_linked, drafts)
    }

    pub(in super::super) fn set_cross_host_links(
        &mut self,
        links: Vec<CrossHostSideThread>,
        drafts: &HashSet<String>,
    ) {
        self.links_loaded = true;
        self.cross_host_links = links;
        self.link_index.rebuild(&self.cross_host_links);
        self.rebuild_rows(drafts);
    }

    pub(in super::super) fn unlink_cross_host_chat(
        &mut self,
        chat_id: &str,
        drafts: &HashSet<String>,
    ) -> bool {
        let before = self.cross_host_links.len();
        self.cross_host_links
            .retain(|link| link.chat_id != chat_id && link.parent_thread_id != chat_id);
        if self.cross_host_links.len() != before {
            self.link_index.rebuild(&self.cross_host_links);
            self.rebuild_rows(drafts);
            return true;
        }
        false
    }

    pub(in super::super) fn forget_host(
        &mut self,
        host_id: HostId,
        drafts: &HashSet<String>,
    ) -> bool {
        let before_raw = self.raw_rows.len();
        self.raw_rows.retain(|row| row.host_id != host_id);
        let key = host_id_to_key(host_id);
        let before_links = self.cross_host_links.len();
        self.cross_host_links
            .retain(|link| link.child_host_id != key && link.parent_host_id != key);
        if self.raw_rows.len() == before_raw && self.cross_host_links.len() == before_links {
            return false;
        }
        self.link_index.rebuild(&self.cross_host_links);
        self.rebuild_raw_indexes();
        self.rebuild_rows(drafts)
    }

    pub(in super::super) fn add_cross_host_side_chat(
        &mut self,
        link: CrossHostSideThread,
        project_id: String,
        project_name: Option<String>,
        host_id: HostId,
        drafts: &HashSet<String>,
    ) {
        upsert_cross_host_link_and_row(
            &mut self.raw_rows,
            &mut self.cross_host_links,
            link,
            project_id,
            project_name,
            host_id,
        );
        self.link_index.rebuild(&self.cross_host_links);
        self.rebuild_raw_indexes();
        self.rebuild_rows(drafts);
    }
}
