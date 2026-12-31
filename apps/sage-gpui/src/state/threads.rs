use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::Context;
use sage_acp_service::SubthreadView;
use sage_domain::repository::FileChange;
use sage_host_protocol::id::HostId;
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};
use sage_ui_model::{ChatRailStatusViewModel, TranscriptSubagent};

use super::WorkbenchState;
use crate::ui::Status;

mod cross_host;
mod detail_cache;
mod list;
mod names;
mod remote;
mod remote_cache;
mod rename_move;
mod row;
mod side_thread;
mod summarize;

use detail_cache::DetailCache;
use list::REFRESH_INTERVAL;
pub use list::{ReadMarksCache, ThreadList, ThreadListChange};
pub(super) use remote::thread_rows;
pub use remote_cache::{MAX_CACHED_REMOTE_THREAD_BYTES, RemoteThreadCache};
pub use row::{ChatWork, SideChat, ThreadKey, ThreadRow};
pub(super) use summarize::{latest_result_text, latest_result_text_in_page};
use summarize::{summarize_thread_async, summarize_thread_sync};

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

impl ThreadSummary {
    pub(crate) fn estimated_bytes(&self) -> usize {
        let chats: usize = self.chat_ids.iter().map(String::capacity).sum();
        let res = self.result.as_ref().map_or(0, |r| r.text.capacity());
        let per_chat: usize = self
            .chat_results
            .values()
            .map(|r| r.chat_id.capacity() + r.text.capacity())
            .sum();
        std::mem::size_of::<Self>()
            + chats
            + res
            + per_chat
            + self.changed_files.len() * std::mem::size_of::<FileChange>()
            + self.delegated_subagents.len() * std::mem::size_of::<SubthreadView>()
            + self.native_subagents.len() * std::mem::size_of::<TranscriptSubagent>()
    }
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
    details: DetailCache,
}

impl Threads {
    pub(super) fn chat_changed(&mut self, chat_id: &str) {
        self.list.chat_changed(chat_id);
        self.details.mark_chat_stale(chat_id);
    }

    pub(super) fn all_changed(&mut self) {
        self.list.all_changed();
        self.details.mark_all_stale();
    }

    pub(super) fn host_changed(&mut self, host_id: HostId) {
        self.list.host_changed(host_id);
        self.details.mark_host_stale(host_id);
    }

    pub(super) fn forget_host(&mut self, host_id: HostId) {
        self.list.forget_host(host_id);
        self.details.forget_host(host_id);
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
        let active = self.hosts.active_host_id;
        let scoped: Vec<(HostId, String, String)> = threads
            .into_iter()
            .map(|(project_id, thread_id)| {
                let host_id = self
                    .async_refresh
                    .threads
                    .list
                    .row_of_chat(thread_id)
                    .map_or(active, |r| r.host_id_for_chat(thread_id));
                (host_id, project_id.to_owned(), thread_id.to_owned())
            })
            .collect();
        self.async_refresh
            .threads
            .details
            .want(scoped.iter().map(|(h, p, t)| (*h, p.as_str(), t.as_str())));
        self.load_wanted_threads(cx);
    }

    pub fn ensure_threads_on_host<'a>(
        &mut self,
        threads: impl IntoIterator<Item = (HostId, &'a str, &'a str)>,
        cx: &mut Context<Self>,
    ) {
        self.async_refresh.threads.details.want(threads);
        self.load_wanted_threads(cx);
    }

    /// Loads outcome details + subthreads strictly on demand for the active peeked/selected
    /// thread with generation cancellation so rapid jumps discard stale replies (`#1397`).
    pub fn request_thread_detail(
        &mut self,
        host_id: HostId,
        project_id: &str,
        thread_id: &str,
        cx: &mut Context<Self>,
    ) -> u64 {
        let key = ThreadKey::new(host_id, thread_id);
        let fallback_rail = self
            .async_refresh
            .threads
            .list
            .row_by_key(&key)
            .and_then(|row| row.rail);
        let (generation, needs_fetch) = self
            .async_refresh
            .threads
            .details
            .begin_active_detail(key.clone(), project_id);
        if !needs_fetch {
            return generation;
        }
        let project_id = project_id.to_owned();
        let runtime = self.runtime.clone();
        self.async_refresh.threads.details.detail_load = Some(cx.spawn(async move |this, cx| {
            let summary = if host_id.is_local() {
                let (rt, pid, tid) = (runtime.clone(), project_id.clone(), key.thread_id.clone());
                cx.background_executor()
                    .spawn(async move {
                        summarize_thread_sync(&rt, host_id, &pid, &tid, fallback_rail)
                    })
                    .await
            } else {
                summarize_thread_async(
                    &runtime,
                    host_id,
                    &project_id,
                    &key.thread_id,
                    fallback_rail,
                )
                .await
            };
            let _ = this.update(cx, |state, cx| {
                if state
                    .async_refresh
                    .threads
                    .details
                    .apply_active_detail(&key, generation, summary)
                {
                    state.forget_started_sends();
                    cx.notify();
                }
            });
        }));
        generation
    }

    pub fn cancel_thread_detail_load(&mut self) -> u64 {
        self.async_refresh.threads.details.cancel_active_detail()
    }

    pub fn thread_detail_generation(&self) -> u64 {
        self.async_refresh.threads.details.detail_generation
    }

    pub fn thread_detail_fetch_count(&self) -> u64 {
        self.async_refresh.threads.details.detail_fetch_count
    }

    pub fn threads_revision(&self) -> u64 {
        self.async_refresh.threads.details.revision
    }

    pub fn thread_summary_on_host(
        &self,
        host_id: HostId,
        thread_id: &str,
    ) -> Option<&Arc<ThreadSummary>> {
        let key = ThreadKey::new(host_id, thread_id);
        self.async_refresh
            .threads
            .details
            .entries
            .get(&key)?
            .summary
            .as_ref()
    }

    pub fn thread_load_error_on_host(&self, host_id: HostId, thread_id: &str) -> Option<&str> {
        let key = ThreadKey::new(host_id, thread_id);
        self.async_refresh
            .threads
            .details
            .entries
            .get(&key)?
            .error
            .as_deref()
    }

    pub fn thread_summary(&self, thread_id: &str) -> Option<&Arc<ThreadSummary>> {
        let host_id = self.host_id_for_thread(thread_id);
        self.thread_summary_on_host(host_id, thread_id).or_else(|| {
            self.async_refresh
                .threads
                .details
                .entries
                .iter()
                .find_map(|(k, e)| (k.thread_id == thread_id).then_some(e.summary.as_ref())?)
        })
    }

    pub fn thread_load_error(&self, thread_id: &str) -> Option<&str> {
        let host_id = self.host_id_for_thread(thread_id);
        self.thread_load_error_on_host(host_id, thread_id)
            .or_else(|| {
                self.async_refresh
                    .threads
                    .details
                    .entries
                    .iter()
                    .find_map(|(k, e)| (k.thread_id == thread_id).then_some(e.error.as_deref())?)
            })
    }

    pub fn thread_status(&self, thread_id: &str) -> Option<Status> {
        let summary = self.thread_summary(thread_id)?;
        let host_id = self.host_id_for_thread(thread_id);
        self.status_of_thread_on_host(host_id, thread_id, &summary.chat_ids, summary.rail)
    }

    pub fn threads_owner_memory_stat(&self) -> OwnerMemoryStat {
        let threads = &self.async_refresh.threads;
        let list_bytes = threads.list.estimated_bytes();
        let detail_bytes = threads.details.estimated_bytes();
        OwnerMemoryStat {
            owner_key: "surface.threads".into(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: (list_bytes + detail_bytes) as u64,
            live_count: threads.list.rows().len() + threads.details.entries.len(),
            cap_bytes: None,
            cap_count: Some(MAX_THREADS),
            active_jobs: threads.list.active_job_count() + threads.details.active_job_count(),
            active_subscriptions: 0,
        }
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
        let threads = &mut self.async_refresh.threads;
        if threads.details.load.is_some() {
            return;
        }
        let Some(key) = threads.details.next_wanted() else {
            return;
        };
        let fallback_rail = threads.list.row_by_key(&key).and_then(|row| row.rail);
        let Some(entry) = threads.details.entries.get_mut(&key) else {
            return;
        };
        let now = cx.background_executor().now();
        let wait = entry.loaded_at.map_or(Duration::ZERO, |at| {
            REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(at))
        });
        if !wait.is_zero() {
            threads.details.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| state.load_wanted_threads(cx));
            }));
            return;
        }
        entry.stale = false;
        entry.loaded_at = Some(now);
        threads.details.wanted.remove(&key);
        threads.details.detail_fetch_count += 1;
        let project_id = entry.project_id.clone();
        let runtime = self.runtime.clone();
        threads.details.load = Some(cx.spawn(async move |this, cx| {
            let summary = if key.host_id.is_local() {
                let (rt, pid, tid) = (runtime.clone(), project_id.clone(), key.thread_id.clone());
                let host = key.host_id;
                cx.background_executor()
                    .spawn(
                        async move { summarize_thread_sync(&rt, host, &pid, &tid, fallback_rail) },
                    )
                    .await
            } else {
                summarize_thread_async(
                    &runtime,
                    key.host_id,
                    &project_id,
                    &key.thread_id,
                    fallback_rail,
                )
                .await
            };
            let _ = this.update(cx, |state, cx| {
                if state
                    .async_refresh
                    .threads
                    .details
                    .apply_background(&key, summary)
                {
                    state.forget_started_sends();
                    cx.notify();
                }
                state.load_wanted_threads(cx);
            });
        }));
    }
}
