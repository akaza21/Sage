#[path = "list_page.rs"]
mod page;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::HostId;

use self::page::load_threads;
use super::{ChatWork, SideChat, ThreadRow};
use crate::state::WorkbenchState;
use crate::ui::Status;

pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct ThreadList {
    rows: Vec<Arc<ThreadRow>>,
    revision: u64,
    loaded: bool,
    error: Option<String>,
    stale: Stale,
    drafts: HashSet<String>,
    started_at: Option<Instant>,
    load: Option<Task<()>>,
}

#[derive(Default)]
enum Stale {
    #[default]
    All,
    Threads(HashSet<String>),
}

impl ThreadList {
    pub fn rows(&self) -> &[Arc<ThreadRow>] {
        &self.rows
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
        let mut rows = self.rows.clone();
        let mut threads = rows.iter_mut();
        if let Some(row) = threads.find(|row| row.chat_ids.iter().any(|id| id == opened_from)) {
            let row = Arc::make_mut(row);
            row.chat_ids.push(chat_id.to_owned());
            row.side_chats.push(SideChat {
                chat_id: chat_id.to_owned(),
                title: String::new(),
                work: ChatWork::default(),
            });
            self.replace(rows);
        }
    }

    pub(in crate::state) fn chat_changed(&mut self, chat_id: &str) {
        let thread_id = self
            .row_of_chat(chat_id)
            .map(|row| row.thread.thread_id.clone());
        match (&mut self.stale, thread_id) {
            (Stale::All, _) => {}
            (Stale::Threads(stale), Some(thread_id)) => {
                stale.insert(thread_id);
            }
            (Stale::Threads(_), None) => self.stale = Stale::All,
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
        self.stale = Stale::All;
    }

    fn is_stale(&self) -> bool {
        !matches!(&self.stale, Stale::Threads(stale) if stale.is_empty())
    }

    fn take_stale(&mut self) -> Option<Vec<String>> {
        match std::mem::replace(&mut self.stale, Stale::Threads(HashSet::new())) {
            Stale::All => None,
            Stale::Threads(stale) => Some(stale.into_iter().collect()),
        }
    }

    fn apply_kept(&mut self, read_now: &[HostId], kept: Vec<Arc<ThreadRow>>) -> bool {
        let mut rows = self.rows.clone();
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
        let (known, mut rows): (Vec<_>, Vec<_>) = self.rows.iter().cloned().partition(|row| {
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

    fn apply_members(&mut self, members: Vec<ThreadMember>, unread: &HashSet<String>) -> bool {
        let mut by_thread: HashMap<String, Vec<ThreadMember>> = HashMap::new();
        for member in members {
            by_thread
                .entry(member.thread_id.clone())
                .or_default()
                .push(member);
        }
        let rows = self
            .rows
            .iter()
            .map(|row| match by_thread.get(&row.thread.thread_id) {
                Some(members) => Arc::new(row.with_members(members, unread)),
                None => row.clone(),
            })
            .collect();
        self.replace(rows)
    }

    pub fn cancel_in_flight_load(&mut self) {
        if self.load.take().is_some() {
            self.stale = Stale::All;
        }
    }

    fn replace(&mut self, mut rows: Vec<Arc<ThreadRow>>) -> bool {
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
}

impl WorkbenchState {
    pub const fn thread_list(&self) -> &ThreadList {
        &self.async_refresh.threads.list
    }

    pub(crate) fn flip_listed_pin(&mut self, thread_id: &str) {
        let list = &mut self.async_refresh.threads.list;
        let row = list
            .rows
            .iter_mut()
            .find(|row| row.thread.thread_id == thread_id);
        if let Some(row) = row {
            let thread = &mut Arc::make_mut(row).thread;
            thread.pinned = !thread.pinned;
            list.revision += 1;
        }
    }

    pub fn listed_thread_status(&self, row: &ThreadRow) -> Option<Status> {
        self.status_of_thread_on_host(row.host_id, &row.thread.thread_id, &row.chat_ids, row.rail)
    }

    pub fn ensure_thread_list(&mut self, cx: &mut Context<Self>) {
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
                        list.stale = Stale::All;
                        if list.error.as_ref() != Some(&error) {
                            list.error = Some(error);
                            cx.notify();
                        }
                    }
                }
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
