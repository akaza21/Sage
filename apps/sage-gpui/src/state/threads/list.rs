use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Context, Task, WeakEntity};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::HostId;

use super::{ChatWork, SideChat, ThreadRow};
use crate::runtime::BackendRuntime;
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;
use crate::ui::Status;

pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const PAGE_THREADS: usize = 128;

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

    pub(super) fn row_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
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

    fn apply_listed(
        &mut self,
        active_host: HostId,
        only: Option<&[String]>,
        listed: Vec<ListedThread>,
        other_rows: Option<Vec<Arc<ThreadRow>>>,
    ) -> bool {
        let (known, mut rows): (Vec<_>, Vec<_>) = self.rows.iter().cloned().partition(|row| {
            row.host_id == active_host && only.is_none_or(|ids| ids.contains(&row.thread.thread_id))
        });
        if let Some(extra) = other_rows {
            rows.retain(|row| row.host_id == active_host);
            rows.extend(extra);
        }
        let known: HashMap<&str, &Arc<ThreadRow>> = known
            .iter()
            .map(|row| (row.thread.thread_id.as_str(), row))
            .collect();
        rows.extend(listed.into_iter().map(|thread| {
            Arc::new(match known.get(thread.thread_id.as_str()) {
                Some(row) => {
                    let mut updated = row.relisted(thread);
                    updated.offline_cached = false;
                    updated
                }
                None => ThreadRow::unloaded_for_host(active_host, thread),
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
        self.status_of_thread(&row.thread.thread_id, &row.chat_ids, row.rail)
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

async fn load_threads(
    state: &WeakEntity<WorkbenchState>,
    runtime: BackendRuntime,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let (only, active_host, active_connected, known_hosts, cached_map) = state
        .update(cx, |state, cx| {
            let list = &mut state.async_refresh.threads.list;
            list.started_at = Some(cx.background_executor().now());
            let only = list.take_stale();
            let active = state.active_host_id();
            let active_conn = state.is_host_connected(&active);
            let known: Vec<(HostId, bool)> = state
                .all_known_hosts()
                .into_iter()
                .map(|h| (h, state.is_host_connected(&h)))
                .collect();
            let cached = state.hosts.cached_threads.clone();
            (only, active, active_conn, known, cached)
        })
        .map_err(closed)?;
    let (rt, ids) = (runtime.clone(), only.clone());
    let mut listed = if active_connected {
        cx.background_executor()
            .spawn(async move { rt.list_threads_for_host(active_host, ids.as_deref()) })
            .await?
    } else {
        Vec::new()
    };
    let mut extra_rows: Option<Vec<Arc<ThreadRow>>> = if only.is_none() {
        let rt_extra = runtime.clone();
        Some(
            cx.background_executor()
                .spawn(async move {
                    let mut out = Vec::new();
                    for (host, connected) in known_hosts {
                        let include_cached = host != active_host || !active_connected;
                        if !include_cached {
                            continue;
                        }
                        if connected {
                            if let Ok(rows) = rt_extra.list_threads_for_host(host, None) {
                                for thread in rows {
                                    out.push(Arc::new(ThreadRow::unloaded_for_host(host, thread)));
                                }
                            }
                        } else if let HostId::Remote(iid) = host
                            && let Some(cached) = cached_map.get(&iid)
                        {
                            for row in cached {
                                let mut cached_row = (**row).clone();
                                cached_row.host_id = host;
                                cached_row.offline_cached = true;
                                out.push(Arc::new(cached_row));
                            }
                        }
                    }
                    out
                })
                .await,
        )
    } else {
        None
    };
    state
        .read_with(cx, |state, _| {
            listed.retain(|thread| {
                !is_untouched_draft(thread) || state.holds_unsent_content(&thread.thread_id)
            });
            if let Some(extra) = extra_rows.as_mut() {
                extra.retain(|row| {
                    !is_untouched_draft(&row.thread)
                        || state.holds_unsent_content(&row.thread.thread_id)
                });
            }
        })
        .map_err(closed)?;
    let threads: Vec<(String, String)> = listed
        .iter()
        .map(|thread| (thread.project_id.clone(), thread.thread_id.clone()))
        .collect();
    state
        .update(cx, |state, cx| {
            state.update_thread_list(cx, |list| {
                list.apply_listed(active_host, only.as_deref(), listed, extra_rows)
            });
        })
        .map_err(closed)?;
    let mut failed = None;
    for page in threads.chunks(PAGE_THREADS) {
        let (rt, page) = (runtime.clone(), page.to_vec());
        let loaded = cx
            .background_executor()
            .spawn(async move { load_page(&rt, active_host, &page) })
            .await;
        let (members, reopened, unread) = match loaded {
            Ok(page) => page,
            Err(error) => {
                failed.get_or_insert(error);
                continue;
            }
        };
        state
            .update(cx, |state, cx| {
                for thread_id in &reopened {
                    state.done_chat_ids.remove(thread_id);
                }
                state.update_thread_list(cx, |list| {
                    list.apply_members(members, &unread) || !reopened.is_empty()
                });
            })
            .map_err(closed)?;
    }
    failed.map_or(Ok(()), Err)
}

fn is_untouched_draft(thread: &ListedThread) -> bool {
    thread.binding_id.is_none() && display_chat_title(&thread.title) == "New chat"
}

type LoadedPage = (Vec<ThreadMember>, Vec<String>, HashSet<String>);

fn load_page(
    runtime: &BackendRuntime,
    host_id: HostId,
    threads: &[(String, String)],
) -> Result<LoadedPage, String> {
    let mut by_project: HashMap<&str, Vec<&str>> = HashMap::new();
    for (project_id, thread_id) in threads {
        by_project.entry(project_id).or_default().push(thread_id);
    }
    let mut members = Vec::new();
    for (project_id, thread_ids) in by_project {
        members.extend(runtime.load_thread_members_for_host(host_id, project_id, &thread_ids)?);
    }
    let results = members.iter().filter_map(newest_result);
    let reopened = runtime.settings().reopen_done_before(results);
    let reopened = reopened.map_err(|error| error.to_string())?;
    let marks = runtime.settings().chat_read_marks();
    let marks = marks.map_err(|error| error.to_string())?.marks;
    let read = marks
        .iter()
        .map(|mark| (mark.chat_id.as_str(), mark.read_through));
    let read: HashMap<_, _> = read.collect();
    let unread = members
        .iter()
        .filter_map(|member| Some((member.status.chat_id.as_str(), finished_at(member)?)))
        .filter(|(id, at)| read.get(id).is_none_or(|read| read < at))
        .map(|(id, _)| id.to_owned())
        .collect();
    Ok((members, reopened, unread))
}

fn finished_at(member: &ThreadMember) -> Option<i64> {
    let turn = member.status.latest_turn.as_ref()?;
    let finished =
        matches!(turn.state, TurnState::Completed | TurnState::Failed) && !member.subagent;
    finished.then_some(turn.terminal_at)?
}

fn newest_result(member: &ThreadMember) -> Option<(&str, i64)> {
    let turn = member.status.latest_turn.as_ref()?;
    let result = matches!(turn.state, TurnState::Completed | TurnState::Failed);
    let is_main = member.status.chat_id.as_str() == member.thread_id;
    let at = if is_main {
        Some(turn.created_at)
    } else {
        turn.terminal_at
    };
    (result && !member.subagent)
        .then_some(at)?
        .map(|at| (member.thread_id.as_str(), at))
}
