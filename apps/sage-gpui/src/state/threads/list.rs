#[path = "list_index.rs"]
mod index;
#[path = "list_page.rs"]
mod page;
#[path = "read_marks.rs"]
mod read_marks;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_store::{ListedThread, ThreadMember, ThreadSummaryCursor};
use sage_host_protocol::id::HostId;
use sage_workbench_store::CrossHostSideThread;

pub use self::index::ThreadListChange;
use self::index::ThreadListIndex;
use self::page::{load_more_for_host, load_threads};
pub use self::read_marks::ReadMarksCache;
pub(super) use self::read_marks::unread_chats;
use super::{SideChat, ThreadKey, ThreadRow};
use crate::state::WorkbenchState;
use crate::ui::Status;

pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn retry_wait(failed_before: u32) -> Duration {
    REFRESH_INTERVAL * (1 << failed_before.min(6))
}

#[derive(Default, Clone)]
pub(super) struct HostPaginationState {
    pub(super) next_cursor: Option<ThreadSummaryCursor>,
    pub(super) loading_more: bool,
}

#[derive(Default)]
pub struct ThreadList {
    index: ThreadListIndex,
    pub(super) read_marks: ReadMarksCache,
    pub(super) pagination: HashMap<HostId, HostPaginationState>,
    pub(super) host_epochs: HashMap<HostId, u64>,
    loaded: bool,
    error: Option<String>,
    stale: Stale,
    unanswered: Unanswered,
    failed_reads: u32,
    retry: Option<Task<()>>,
    drafts: HashSet<String>,
    started_at: Option<Instant>,
    load: Option<Task<()>>,
    load_more_task: Option<Task<()>>,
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
        self.index.rows()
    }

    pub(super) fn raw_rows(&self) -> &[Arc<ThreadRow>] {
        self.index.raw_rows()
    }

    pub const fn revision(&self) -> u64 {
        self.index.revision()
    }

    pub fn last_change(&self) -> &ThreadListChange {
        self.index.last_change()
    }

    pub const fn sort_count(&self) -> u64 {
        self.index.sort_count()
    }

    pub const fn last_rows_visited(&self) -> usize {
        self.index.last_rows_visited()
    }

    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn has_more_pages(&self) -> bool {
        self.pagination.values().any(|p| p.next_cursor.is_some())
    }

    pub fn is_loading_more(&self) -> bool {
        self.pagination.values().any(|p| p.loading_more)
    }

    pub fn row_by_key(&self, key: &ThreadKey) -> Option<&Arc<ThreadRow>> {
        self.index.row_by_key(key)
    }

    pub fn row_of_chat_on_host(&self, host_id: HostId, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        self.index.row_of_chat_on_host(host_id, chat_id)
    }

    pub(in crate::state) fn row_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        self.index.row_of_chat(chat_id)
    }

    pub(super) fn estimated_bytes(&self) -> usize {
        self.index.estimated_bytes()
    }

    pub(super) fn active_job_count(&self) -> usize {
        usize::from(self.load.is_some())
            + usize::from(self.load_more_task.is_some())
            + usize::from(self.retry.is_some())
    }

    pub(super) fn bump_host_epoch(&mut self, host_id: HostId) -> u64 {
        let entry = self.host_epochs.entry(host_id).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    pub(super) fn host_epoch(&self, host_id: HostId) -> u64 {
        self.host_epochs.get(&host_id).copied().unwrap_or(0)
    }

    pub(in crate::state) fn add_side_chat(&mut self, opened_from: &str, chat_id: &str) {
        self.index.add_side_chat(opened_from, chat_id, &self.drafts);
    }

    pub(in crate::state) fn chat_changed(&mut self, chat_id: &str) {
        let raw_keys = self.index.raw_keys_for_chat(chat_id);
        let folded_keys = self.index.folded_keys_for_chat(chat_id);
        if raw_keys.is_empty() && folded_keys.is_empty() {
            self.stale.all = true;
            return;
        }
        for key in raw_keys.into_iter().chain(folded_keys) {
            self.stale.threads.insert(key.thread_id);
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
        self.bump_host_epoch(host_id);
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

    pub fn mark_chat_on_host(
        &mut self,
        host_id: Option<HostId>,
        chat_id: &str,
        unread: bool,
    ) -> bool {
        self.read_marks
            .record_override(host_id, chat_id, unread, sage_core::time::now_millis());
        self.index.mark_chat(host_id, chat_id, unread, &self.drafts)
    }

    pub(super) fn mark_chat(&mut self, chat_id: &str, unread: bool) -> bool {
        self.mark_chat_on_host(None, chat_id, unread)
    }

    pub fn flip_pin_on_host(&mut self, host_id: Option<HostId>, thread_id: &str) -> bool {
        self.index.flip_pin(host_id, thread_id, &self.drafts)
    }

    pub fn apply_kept(&mut self, read_now: &[HostId], kept: Vec<Arc<ThreadRow>>) -> bool {
        self.index.apply_kept(read_now, kept, &self.drafts)
    }

    pub fn apply_listed_page(
        &mut self,
        host_id: HostId,
        only: Option<&[String]>,
        missing_ids: &[String],
        listed: Vec<ListedThread>,
        append_page: bool,
    ) -> bool {
        let first = !std::mem::replace(&mut self.loaded, true);
        let changed = self.index.apply_listed_page(
            host_id,
            only,
            missing_ids,
            listed,
            append_page,
            &self.drafts,
        );
        changed || first
    }

    pub fn apply_members(
        &mut self,
        host_id: HostId,
        members: Vec<ThreadMember>,
        unread: &HashSet<String>,
    ) -> bool {
        self.index
            .apply_members(host_id, members, unread, &self.drafts)
    }

    pub fn cancel_in_flight_load(&mut self) {
        if self.load.take().is_some() {
            self.stale.all = true;
        }
        self.load_more_task = None;
    }

    pub(in crate::state) fn links_loaded(&self) -> bool {
        self.index.links_loaded()
    }

    pub(in crate::state) fn set_cross_host_links(&mut self, links: Vec<CrossHostSideThread>) {
        self.index.set_cross_host_links(links, &self.drafts);
    }

    pub(super) fn has_cross_host_link(&self, chat_id: &str) -> bool {
        self.index.has_cross_host_link(chat_id)
    }

    pub(super) fn child_parent_ids(&self) -> HashMap<String, String> {
        self.index.child_parent_ids()
    }

    pub(in crate::state) fn unlink_cross_host_chat(&mut self, chat_id: &str) {
        if self.index.unlink_cross_host_chat(chat_id, &self.drafts) {
            self.stale.all = true;
        }
    }

    pub(super) fn forget_host(&mut self, host_id: HostId) {
        self.pagination.remove(&host_id);
        self.bump_host_epoch(host_id);
        self.stale.hosts.remove(&host_id);
        self.unanswered.hosts.remove(&host_id);
        self.index.forget_host(host_id, &self.drafts);
    }

    pub(in crate::state) fn add_cross_host_side_chat(
        &mut self,
        link: CrossHostSideThread,
        project_id: String,
        project_name: Option<String>,
        host_id: HostId,
    ) {
        self.index
            .add_cross_host_side_chat(link, project_id, project_name, host_id, &self.drafts);
    }

    pub fn read_marks_cache_mut(&mut self) -> &mut ReadMarksCache {
        &mut self.read_marks
    }
}

impl WorkbenchState {
    pub const fn thread_list(&self) -> &ThreadList {
        &self.async_refresh.threads.list
    }

    pub(crate) fn flip_listed_pin(&mut self, thread_id: &str) {
        self.async_refresh
            .threads
            .list
            .flip_pin_on_host(None, thread_id);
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

    /// Loads the next keyset-paged slice of active threads for any host that has a cursor (`#1426`).
    pub fn load_more_threads(&mut self, cx: &mut Context<Self>) {
        let target = {
            let list = &self.async_refresh.threads.list;
            if list.load_more_task.is_some() {
                return;
            }
            list.pagination.iter().find_map(|(&host_id, page)| {
                (!page.loading_more)
                    .then_some(page.next_cursor.clone())
                    .flatten()
                    .map(|cursor| (host_id, cursor))
            })
        };
        let Some((host_id, cursor)) = target else {
            return;
        };
        let list = &mut self.async_refresh.threads.list;
        if let Some(page) = list.pagination.get_mut(&host_id) {
            page.loading_more = true;
        }
        let runtime = self.runtime.clone();
        list.load_more_task = Some(cx.spawn(async move |this, cx| {
            let _ = load_more_for_host(host_id, cursor, &this, &runtime, cx).await;
            let _ = this.update(cx, |state, cx| {
                let list = &mut state.async_refresh.threads.list;
                list.load_more_task = None;
                if let Some(page) = list.pagination.get_mut(&host_id) {
                    page.loading_more = false;
                }
                cx.notify();
            });
        }));
        cx.notify();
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
