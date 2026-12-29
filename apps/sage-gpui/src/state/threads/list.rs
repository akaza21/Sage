#[path = "list_page.rs"]
mod page;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::HostId;
use sage_workbench_store::CrossHostSideThread;

use self::page::load_threads;
pub(super) use self::page::unread_chats;
use super::cross_host::{
    CrossHostLinkIndex, fold_cross_host_rows, host_id_to_key, upsert_cross_host_link_and_row,
};
use super::{SideChat, ThreadRow};
use crate::state::WorkbenchState;
use crate::ui::Status;

pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn retry_wait(failed_before: u32) -> Duration {
    REFRESH_INTERVAL * (1 << failed_before.min(6))
}

#[derive(Default)]
pub struct ThreadList {
    raw_rows: Vec<Arc<ThreadRow>>,
    cross_host_links: Vec<CrossHostSideThread>,
    link_index: CrossHostLinkIndex,
    links_loaded: bool,
    rows: Vec<Arc<ThreadRow>>,
    revision: u64,
    loaded: bool,
    error: Option<String>,
    stale: Stale,
    unanswered: Unanswered,
    failed_reads: u32,
    retry: Option<Task<()>>,
    drafts: HashSet<String>,
    started_at: Option<Instant>,
    load: Option<Task<()>>,
}

#[derive(Default)]
struct Unanswered {
    hosts: HashSet<HostId>,
    threads: HashSet<String>,
}

struct Stale {
    all: bool,
    hosts: HashSet<HostId>,
    threads: HashSet<String>,
}

impl Default for Stale {
    fn default() -> Self {
        Self {
            all: true,
            hosts: HashSet::new(),
            threads: HashSet::new(),
        }
    }
}

impl Stale {
    fn covers(&self, host_id: HostId) -> bool {
        self.all || self.hosts.contains(&host_id)
    }
}

impl ThreadList {
    pub fn rows(&self) -> &[Arc<ThreadRow>] {
        &self.rows
    }

    pub(super) fn raw_rows(&self) -> &[Arc<ThreadRow>] {
        &self.raw_rows
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(in crate::state) fn row_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        self.rows
            .iter()
            .find(|row| row.chat_ids.iter().any(|id| id == chat_id))
    }

    pub(in crate::state) fn add_side_chat(&mut self, opened_from: &str, chat_id: &str) {
        let mut rows = self.raw_rows.clone();
        let mut threads = rows.iter_mut();
        if let Some(row) = threads.find(|row| row.chat_ids.iter().any(|id| id == opened_from)) {
            Arc::make_mut(row).add_side_chat(chat_id.to_owned(), String::new());
            self.replace(rows);
        }
    }

    pub(in crate::state) fn chat_changed(&mut self, chat_id: &str) {
        let raw_id = self
            .raw_rows
            .iter()
            .find(|row| row.chat_ids.iter().any(|id| id == chat_id))
            .map(|row| row.thread.thread_id.clone());
        let folded_id = self
            .row_of_chat(chat_id)
            .map(|row| row.thread.thread_id.clone());
        if raw_id.is_none() && folded_id.is_none() {
            self.stale.all = true;
            return;
        }
        if let Some(id) = raw_id {
            self.stale.threads.insert(id);
        }
        if let Some(id) = folded_id {
            self.stale.threads.insert(id);
        }
    }

    pub(in crate::state) fn drafts_changed(&mut self, drafts: HashSet<String>) -> bool {
        let before = std::mem::replace(&mut self.drafts, drafts.clone());
        for chat_id in before.symmetric_difference(&drafts) {
            self.chat_changed(chat_id);
        }
        before != drafts
    }

    pub(in crate::state) fn all_changed(&mut self) {
        self.stale.all = true;
    }

    pub(super) fn host_changed(&mut self, host_id: HostId) {
        self.stale.hosts.insert(host_id);
    }

    fn is_stale(&self) -> bool {
        self.stale.all || !self.stale.hosts.is_empty() || !self.stale.threads.is_empty()
    }

    fn take_stale(&mut self) -> Stale {
        let nothing = Stale {
            all: false,
            hosts: HashSet::new(),
            threads: HashSet::new(),
        };
        std::mem::replace(&mut self.stale, nothing)
    }

    pub(super) fn mark_chat(&mut self, chat_id: &str, unread: bool) {
        let mut rows = self.raw_rows.clone();
        for row in &mut rows {
            if row.host_id.is_remote() && row.chat_ids.iter().any(|id| id == chat_id) {
                Arc::make_mut(row).mark_chat(chat_id, unread);
            }
        }
        self.replace(rows);
    }

    fn apply_kept(&mut self, read_now: &[HostId], kept: Vec<Arc<ThreadRow>>) -> bool {
        let mut rows = self.raw_rows.clone();
        rows.retain(|row| read_now.contains(&row.host_id));
        rows.extend(kept);
        self.replace(rows)
    }

    fn apply_listed(
        &mut self,
        host_id: HostId,
        only: Option<&[String]>,
        listed: Vec<ListedThread>,
    ) -> bool {
        let (known, mut rows): (Vec<_>, Vec<_>) = self.raw_rows.iter().cloned().partition(|row| {
            row.host_id == host_id && only.is_none_or(|ids| ids.contains(&row.thread.thread_id))
        });
        let known: HashMap<&str, &Arc<ThreadRow>> = known
            .iter()
            .map(|row| (row.thread.thread_id.as_str(), row))
            .collect();
        rows.extend(listed.into_iter().map(|thread| {
            Arc::new(match known.get(thread.thread_id.as_str()) {
                Some(row) => ThreadRow {
                    offline_cached: false,
                    ..row.relisted(thread)
                },
                None => ThreadRow::unloaded_for_host(host_id, thread),
            })
        }));
        let first = !std::mem::replace(&mut self.loaded, true);
        self.replace(rows) || first
    }

    fn apply_members(
        &mut self,
        host_id: HostId,
        members: Vec<ThreadMember>,
        unread: &HashSet<String>,
    ) -> bool {
        let mut by_thread: HashMap<String, Vec<ThreadMember>> = HashMap::new();
        for member in members {
            by_thread
                .entry(member.thread_id.clone())
                .or_default()
                .push(member);
        }
        let rows = self
            .raw_rows
            .iter()
            .map(|row| match by_thread.get(&row.thread.thread_id) {
                Some(members) if row.host_id == host_id => {
                    Arc::new(row.with_members(members, unread))
                }
                _ => row.clone(),
            })
            .collect();
        self.replace(rows)
    }

    pub fn cancel_in_flight_load(&mut self) {
        if self.load.take().is_some() {
            self.stale.all = true;
        }
    }

    fn replace(&mut self, rows: Vec<Arc<ThreadRow>>) -> bool {
        self.raw_rows = rows;
        self.rebuild_rows()
    }

    fn rebuild_rows(&mut self) -> bool {
        let mut rows = fold_cross_host_rows(&self.raw_rows, &self.cross_host_links);
        rows.sort_by(|a, b| {
            (b.settled_at, &b.thread.thread_id).cmp(&(a.settled_at, &a.thread.thread_id))
        });
        let changed = rows != self.rows;
        if changed {
            self.rows = rows;
            self.revision += 1;
        }
        changed
    }

    pub(in crate::state) fn links_loaded(&self) -> bool {
        self.links_loaded
    }

    pub(in crate::state) fn set_cross_host_links(&mut self, links: Vec<CrossHostSideThread>) {
        self.links_loaded = true;
        self.cross_host_links = links;
        self.link_index.rebuild(&self.cross_host_links);
        self.rebuild_rows();
    }

    pub(super) fn linked_parent_of(&self, chat_id: &str) -> Option<(HostId, &str)> {
        self.link_index.parent_of(chat_id)
    }

    pub(super) fn linked_children_of(&self, parent_id: &str) -> &[(HostId, String)] {
        self.link_index.children_of(parent_id)
    }

    pub(super) fn child_parent_ids(&self) -> HashMap<String, String> {
        self.link_index.child_parent_ids()
    }

    pub(super) fn has_raw_row(&self, host_id: HostId, thread_id: &str) -> bool {
        self.raw_rows
            .iter()
            .any(|row| row.host_id == host_id && row.thread.thread_id == thread_id)
    }

    pub(in crate::state) fn unlink_cross_host_chat(&mut self, chat_id: &str) {
        let before = self.cross_host_links.len();
        self.cross_host_links
            .retain(|link| link.chat_id != chat_id && link.parent_thread_id != chat_id);
        if self.cross_host_links.len() != before {
            self.link_index.rebuild(&self.cross_host_links);
            self.rebuild_rows();
        }
    }

    pub(in crate::state) fn forget_cross_host_links_for_host(&mut self, host_id: HostId) {
        let key = host_id_to_key(host_id);
        let before = self.cross_host_links.len();
        self.cross_host_links
            .retain(|link| link.child_host_id != key && link.parent_host_id != key);
        if self.cross_host_links.len() != before {
            self.link_index.rebuild(&self.cross_host_links);
            self.rebuild_rows();
        }
    }

    pub(in crate::state) fn add_cross_host_side_chat(
        &mut self,
        link: CrossHostSideThread,
        project_id: String,
        project_name: Option<String>,
        host_id: HostId,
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
        self.rebuild_rows();
    }
}

impl WorkbenchState {
    pub const fn thread_list(&self) -> &ThreadList {
        &self.async_refresh.threads.list
    }

    pub(crate) fn flip_listed_pin(&mut self, thread_id: &str) {
        let list = &mut self.async_refresh.threads.list;
        let row = list
            .raw_rows
            .iter_mut()
            .find(|row| row.thread.thread_id == thread_id);
        if let Some(row) = row {
            let thread = &mut Arc::make_mut(row).thread;
            thread.pinned = !thread.pinned;
            list.rebuild_rows();
        }
    }

    pub fn listed_thread_status(&self, row: &ThreadRow) -> Option<Status> {
        self.status_with_done_for_row(row, self.done_chat_ids.contains(&row.thread.thread_id))
    }

    pub fn side_chat_status(&self, host_id: HostId, side: &SideChat) -> Option<Status> {
        self.status_of_thread_on_host(host_id, &side.chat_id, &side.work.chat_ids, side.work.rail)
    }

    pub fn ensure_thread_list(&mut self, cx: &mut Context<Self>) {
        self.ensure_cross_host_links_loaded();
        let list = &mut self.async_refresh.threads.list;
        if list.load.is_some() || !list.is_stale() {
            return;
        }
        let now = cx.background_executor().now();
        let wait = list.started_at.map_or(Duration::ZERO, |at| {
            REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(at))
        });
        let runtime = self.runtime.clone();
        list.load = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let loaded = load_threads(&this, runtime, cx).await;
            let _ = this.update(cx, |state, cx| {
                let list = &mut state.async_refresh.threads.list;
                list.load = None;
                match loaded {
                    Ok(()) => {
                        if list.error.take().is_some() {
                            cx.notify();
                        }
                        state.ensure_thread_list(cx);
                    }
                    Err(error) => {
                        list.stale.all = true;
                        if list.error.as_ref() != Some(&error) {
                            list.error = Some(error);
                            cx.notify();
                        }
                    }
                }
            });
        }));
    }

    fn retry_reading(
        &mut self,
        host_id: HostId,
        threads: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.async_refresh.threads.list;
        match threads {
            Some(threads) => list.unanswered.threads.extend(threads),
            None => {
                list.unanswered.hosts.insert(host_id);
            }
        }
        let wait = retry_wait(list.failed_reads);
        list.failed_reads += 1;
        list.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |state, cx| {
                let list = &mut state.async_refresh.threads.list;
                let unanswered = std::mem::take(&mut list.unanswered);
                list.stale.hosts.extend(unanswered.hosts);
                list.stale.threads.extend(unanswered.threads);
                state.ensure_thread_list(cx);
            });
        }));
    }

    fn update_thread_list(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut ThreadList) -> bool,
    ) {
        if update(&mut self.async_refresh.threads.list) {
            cx.notify();
        }
    }
}
