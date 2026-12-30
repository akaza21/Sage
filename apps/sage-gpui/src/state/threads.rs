use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_service::SubthreadView;
use sage_domain::repository::FileChange;
use sage_host_protocol::id::HostId;
use sage_ui_model::{ChatRailStatusViewModel, TranscriptSubagent};

use super::WorkbenchState;
use crate::ui::Status;

mod cross_host;
mod list;
mod names;
mod remote;
mod rename_move;
mod row;
mod side_thread;
mod summarize;

use list::REFRESH_INTERVAL;
pub use list::ThreadList;
pub(super) use remote::thread_rows;
pub use row::{ChatWork, SideChat, ThreadRow};
use summarize::summarize_thread;
pub(super) use summarize::{latest_result_text, latest_result_text_in_page};

pub const MAX_THREADS_PER_CALL: usize = 128;
const MAX_THREADS: usize = 4 * MAX_THREADS_PER_CALL;
const MAX_FILES: usize = 64;
const MAX_NATIVE_SUBAGENTS: usize = 64;
const MAX_RESULT_BYTES: usize = 4_096;

#[derive(Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    pub chat_ids: Vec<String>,
    pub rail: Option<ChatRailStatusViewModel>,
    pub started_at: Option<i64>,
    pub result: Option<ThreadResult>,
    pub chat_results: HashMap<String, ThreadResult>,
    pub changed_file_count: usize,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: Vec<FileChange>,
    pub delegated_subagents: Vec<SubthreadView>,
    pub native_subagents: Vec<TranscriptSubagent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadResult {
    pub chat_id: String,
    pub text: String,
    pub failed: bool,
    pub created_at: i64,
}

#[derive(Default)]
pub(super) struct Threads {
    pub(super) list: ThreadList,
    entries: HashMap<String, ThreadEntry>,
    wanted: HashSet<String>,
    uses: u64,
    revision: u64,
    load: Option<Task<()>>,
    changed_during_load: HashSet<String>,
    wait: Option<Task<()>>,
}

struct ThreadEntry {
    project_id: String,
    summary: Option<Arc<ThreadSummary>>,
    error: Option<String>,
    loaded_at: Option<Instant>,
    stale: bool,
    last_use: u64,
}

impl Threads {
    pub(super) fn chat_changed(&mut self, chat_id: &str) {
        self.list.chat_changed(chat_id);
        if self.load.is_some() {
            self.changed_during_load.insert(chat_id.to_owned());
        }
        for (thread_id, entry) in &mut self.entries {
            entry.stale |= thread_id == chat_id
                || entry
                    .summary
                    .as_ref()
                    .is_some_and(|summary| summary.chat_ids.iter().any(|id| id == chat_id));
        }
    }

    pub(super) fn all_changed(&mut self) {
        self.list.all_changed();
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
    }

    pub(super) fn host_changed(&mut self, host_id: HostId) {
        self.list.host_changed(host_id);
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
    }

    fn want<'a>(&mut self, threads: impl IntoIterator<Item = (&'a str, &'a str)>) {
        for (project_id, thread_id) in threads.into_iter().take(MAX_THREADS_PER_CALL) {
            self.uses += 1;
            let entry = self
                .entries
                .entry(thread_id.to_owned())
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
                self.wanted.insert(thread_id.to_owned());
            }
        }
        if self.entries.len() > MAX_THREADS {
            let mut uses: Vec<u64> = self.entries.values().map(|entry| entry.last_use).collect();
            uses.sort_unstable_by(|a, b| b.cmp(a));
            let oldest_kept = uses[MAX_THREADS - 1];
            self.entries
                .retain(|_, entry| entry.last_use >= oldest_kept);
            self.wanted.retain(|id| self.entries.contains_key(id));
        }
    }

    fn next_wanted(&self) -> Option<String> {
        self.wanted
            .iter()
            .filter_map(|thread_id| self.entries.get_key_value(thread_id))
            .min_by_key(|(_, entry)| (entry.loaded_at, entry.last_use))
            .map(|(thread_id, _)| thread_id.clone())
    }

    fn apply(&mut self, thread_id: &str, loaded: Result<Option<ThreadSummary>, String>) -> bool {
        self.load = None;
        let changed_chats = std::mem::take(&mut self.changed_during_load);
        let Some(entry) = self.entries.get_mut(thread_id) else {
            return false;
        };
        if let Ok(Some(summary)) = &loaded
            && summary.chat_ids.iter().any(|id| changed_chats.contains(id))
        {
            entry.stale = true;
            self.wanted.insert(thread_id.to_owned());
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
}

impl WorkbenchState {
    pub(super) fn ensure_cross_host_links_loaded(&mut self) {
        if self.async_refresh.threads.list.links_loaded() {
            return;
        }
        let links = self
            .runtime
            .settings()
            .cross_host_side_threads()
            .unwrap_or_default();
        self.async_refresh.threads.list.set_cross_host_links(links);
    }

    pub fn ensure_threads<'a>(
        &mut self,
        threads: impl IntoIterator<Item = (&'a str, &'a str)>,
        cx: &mut Context<Self>,
    ) {
        self.async_refresh.threads.want(threads);
        self.load_wanted_threads(cx);
    }

    pub fn threads_revision(&self) -> u64 {
        self.async_refresh.threads.revision
    }

    pub fn thread_summary(&self, thread_id: &str) -> Option<&Arc<ThreadSummary>> {
        let entry = self.async_refresh.threads.entries.get(thread_id)?;
        entry.summary.as_ref()
    }

    pub fn thread_load_error(&self, thread_id: &str) -> Option<&str> {
        let entry = self.async_refresh.threads.entries.get(thread_id)?;
        entry.error.as_deref()
    }

    pub fn thread_status(&self, thread_id: &str) -> Option<Status> {
        let summary = self.thread_summary(thread_id)?;
        let host_id = self.host_id_for_thread(thread_id);
        self.status_of_thread_on_host(host_id, thread_id, &summary.chat_ids, summary.rail)
    }

    pub(crate) fn words_without_status(&self, row: &ThreadRow) -> &'static str {
        if row.ever_loaded {
            "Not started"
        } else if self.is_out_of_reach(row) {
            "Not loaded"
        } else {
            "Loading…"
        }
    }

    pub(crate) fn is_out_of_reach(&self, row: &ThreadRow) -> bool {
        !row.ever_loaded && !self.is_host_connected(&row.host_id)
    }

    pub fn status_after_done_toggle(&self, row: &ThreadRow) -> Option<Status> {
        let done = !self.done_chat_ids.contains(&row.thread.thread_id);
        self.status_with_done_for_row(row, done)
    }

    pub(super) fn status_with_done_for_row(&self, row: &ThreadRow, done: bool) -> Option<Status> {
        self.status_with_done(done, &row.chat_ids, row.rail, |chat_id| {
            row.host_id_for_chat(chat_id)
        })
    }

    pub(super) fn status_of_thread_on_host(
        &self,
        host_id: HostId,
        thread_id: &str,
        chat_ids: &[String],
        rail: Option<ChatRailStatusViewModel>,
    ) -> Option<Status> {
        self.status_with_done(
            self.done_chat_ids.contains(thread_id),
            chat_ids,
            rail,
            |_| host_id,
        )
    }

    fn status_with_done(
        &self,
        done: bool,
        chat_ids: &[String],
        rail: Option<ChatRailStatusViewModel>,
        host_of: impl Fn(&str) -> HostId,
    ) -> Option<Status> {
        let Some(rail) = rail else {
            if chat_ids.iter().any(|chat| self.is_chat_busy(chat)) {
                return Some(Status::Running);
            }
            let failed_to_send =
                || (chat_ids.iter()).any(|chat| self.last_send_errors.contains_key(chat));
            return (done.then_some(Status::Done))
                .or_else(|| failed_to_send().then_some(Status::Failed));
        };
        let attention = chat_ids
            .iter()
            .find_map(|chat_id| self.open_request_attention_for_host(host_of(chat_id), chat_id));
        Some(Status::of_chat(
            Some(rail.with_open_request(attention)),
            done,
        ))
    }

    fn load_wanted_threads(&mut self, cx: &mut Context<Self>) {
        let active_host_id = self.hosts.active_host_id;
        let threads = &mut self.async_refresh.threads;
        if threads.load.is_some() {
            return;
        }
        let Some(thread_id) = threads.next_wanted() else {
            return;
        };
        let host_id = threads
            .list
            .row_of_chat(&thread_id)
            .map_or(active_host_id, |r| r.host_id_for_chat(&thread_id));
        let Some(entry) = threads.entries.get_mut(&thread_id) else {
            return;
        };
        let now = cx.background_executor().now();
        let wait = entry.loaded_at.map_or(Duration::ZERO, |at| {
            REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(at))
        });
        if !wait.is_zero() {
            threads.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| state.load_wanted_threads(cx));
            }));
            return;
        }
        entry.stale = false;
        entry.loaded_at = Some(now);
        threads.wanted.remove(&thread_id);
        let project_id = entry.project_id.clone();
        let runtime = self.runtime.clone();
        threads.load = Some(cx.spawn(async move |this, cx| {
            let (thread_id, summary) = cx
                .background_executor()
                .spawn(async move {
                    let summary = summarize_thread(&runtime, host_id, &project_id, &thread_id);
                    (thread_id, summary)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                let threads = &mut state.async_refresh.threads;
                if threads.apply(&thread_id, summary) {
                    state.forget_started_sends();
                    cx.notify();
                }
                state.load_wanted_threads(cx);
            });
        }));
    }
}
