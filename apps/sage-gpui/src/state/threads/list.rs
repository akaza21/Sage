use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Context, Task, WeakEntity};
use sage_acp_protocol::contract::SageProjectId;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ListedThread, ThreadMember, list_threads, load_thread_members};
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::{
    ChatRailStatusViewModel, RailAttention, RailSessionStatus, SubagentUiState,
    project_chat_rail_status,
};

use crate::runtime::BackendRuntime;
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;
use crate::ui::Status;

pub(super) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const PAGE_THREADS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub thread: ListedThread,
    pub chat_ids: Vec<String>,
    pub side_chats: Vec<SideChat>,
    pub rail: Option<ChatRailStatusViewModel>,
    pub main_chat_rail: Option<ChatRailStatusViewModel>,
    pub loaded: bool,
    settled_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideChat {
    pub chat_id: String,
    pub title: String,
    pub rail: Option<ChatRailStatusViewModel>,
}

#[derive(Default)]
pub struct ThreadList {
    rows: Vec<Arc<ThreadRow>>,
    revision: u64,
    loaded: bool,
    error: Option<String>,
    stale: Stale,
    started_at: Option<Instant>,
    load: Option<Task<()>>,
}

#[derive(Default)]
enum Stale {
    #[default]
    All,
    Threads(HashSet<String>),
}

impl ThreadRow {
    fn unloaded(thread: ListedThread) -> Self {
        Self {
            settled_at: thread.updated_at,
            chat_ids: vec![thread.thread_id.clone()],
            side_chats: Vec::new(),
            rail: None,
            main_chat_rail: None,
            loaded: false,
            thread,
        }
    }

    fn relisted(&self, listed: ListedThread) -> Self {
        Self {
            thread: ListedThread {
                updated_at: listed.updated_at.max(self.thread.updated_at),
                ..listed
            },
            ..self.clone()
        }
    }

    fn with_members(&self, members: &[ThreadMember]) -> Self {
        let turns = || {
            members
                .iter()
                .filter_map(|member| member.status.latest_turn.as_ref())
        };
        let updated_at = turns().map(|turn| turn.updated_at).max();
        let settled_at = turns()
            .map(|turn| turn.terminal_at.unwrap_or(turn.created_at))
            .max();
        let mut side_chats: Vec<_> = members
            .iter()
            .filter(|member| !member.subagent && member.parent_chat_id.is_some())
            .collect();
        side_chats.sort_by_key(|member| (member.created_at, member.status.chat_id.as_str()));
        let main_chat = members
            .iter()
            .filter(|member| member.status.chat_id.as_str() == member.thread_id);
        Self {
            thread: ListedThread {
                updated_at: updated_at.max(Some(self.thread.updated_at)).unwrap_or(0),
                ..self.thread.clone()
            },
            chat_ids: members
                .iter()
                .map(|member| member.status.chat_id.as_str().to_owned())
                .collect(),
            side_chats: side_chats
                .into_iter()
                .map(|member| SideChat {
                    chat_id: member.status.chat_id.as_str().to_owned(),
                    title: member.status.title.as_str().to_owned(),
                    rail: thread_rail(std::iter::once(member)),
                })
                .collect(),
            rail: thread_rail(members.iter()),
            main_chat_rail: thread_rail(main_chat),
            loaded: true,
            settled_at: settled_at.unwrap_or(self.settled_at),
        }
    }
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
                rail: None,
            });
            self.replace(rows);
        }
    }

    pub(super) fn chat_changed(&mut self, chat_id: &str) {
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

    pub(super) fn all_changed(&mut self) {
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

    fn apply_listed(&mut self, only: Option<&[String]>, listed: Vec<ListedThread>) -> bool {
        let (known, mut rows): (Vec<_>, Vec<_>) = self
            .rows
            .iter()
            .cloned()
            .partition(|row| only.is_none_or(|ids| ids.contains(&row.thread.thread_id)));
        let known: HashMap<&str, &Arc<ThreadRow>> = known
            .iter()
            .map(|row| (row.thread.thread_id.as_str(), row))
            .collect();
        rows.extend(listed.into_iter().map(|thread| {
            Arc::new(match known.get(thread.thread_id.as_str()) {
                Some(row) => row.relisted(thread),
                None => ThreadRow::unloaded(thread),
            })
        }));
        let first = !std::mem::replace(&mut self.loaded, true);
        self.replace(rows) || first
    }

    fn apply_members(&mut self, members: Vec<ThreadMember>) -> bool {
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
                Some(members) => Arc::new(row.with_members(members)),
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

    pub fn listed_thread_status(&self, row: &ThreadRow) -> Option<Status> {
        self.status_of_thread(&row.thread.thread_id, &row.chat_ids, row.rail)
    }

    pub fn ensure_thread_list(&mut self, cx: &mut Context<Self>) {
        let list = &mut self.async_refresh.threads.list;
        if self.window_mode == WorkbenchWindowMode::Editor
            || list.load.is_some()
            || !list.is_stale()
        {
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
    let only = state
        .update(cx, |state, cx| {
            let list = &mut state.async_refresh.threads.list;
            list.started_at = Some(cx.background_executor().now());
            list.take_stale()
        })
        .map_err(closed)?;
    let (rt, ids) = (runtime.clone(), only.clone());
    let mut listed = cx
        .background_executor()
        .spawn(async move { list_threads(rt.database(), ids.as_deref()) })
        .await
        .map_err(|error| error.to_string())?;
    listed.retain(|thread| !is_untouched_draft(thread));
    let threads: Vec<(String, String)> = listed
        .iter()
        .map(|thread| (thread.project_id.clone(), thread.thread_id.clone()))
        .collect();
    state
        .update(cx, |state, cx| {
            state.update_thread_list(cx, |list| list.apply_listed(only.as_deref(), listed));
        })
        .map_err(closed)?;
    let mut failed = None;
    for page in threads.chunks(PAGE_THREADS) {
        let (rt, page) = (runtime.clone(), page.to_vec());
        let loaded = cx
            .background_executor()
            .spawn(async move { load_page(&rt, &page) })
            .await;
        let (members, reopened) = match loaded {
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
                    list.apply_members(members) || !reopened.is_empty()
                });
            })
            .map_err(closed)?;
    }
    failed.map_or(Ok(()), Err)
}

fn is_untouched_draft(thread: &ListedThread) -> bool {
    thread.binding_id.is_none() && display_chat_title(&thread.title) == "New chat"
}

fn load_page(
    runtime: &BackendRuntime,
    threads: &[(String, String)],
) -> Result<(Vec<ThreadMember>, Vec<String>), String> {
    let mut by_project: HashMap<&str, Vec<&str>> = HashMap::new();
    for (project_id, thread_id) in threads {
        by_project.entry(project_id).or_default().push(thread_id);
    }
    let mut members = Vec::new();
    for (project_id, thread_ids) in by_project {
        let project = SageProjectId::parse(project_id).map_err(|error| error.to_string())?;
        members.extend(
            load_thread_members(runtime.database(), &project, &thread_ids)
                .map_err(|error| error.to_string())?,
        );
    }
    let results = members.iter().filter_map(newest_result);
    let reopened = runtime.settings().reopen_done_before(results);
    Ok((members, reopened.map_err(|error| error.to_string())?))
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

pub(super) fn thread_rail<'a>(
    members: impl Iterator<Item = &'a ThreadMember> + Clone,
) -> Option<ChatRailStatusViewModel> {
    let latest = members
        .clone()
        .filter(|member| !member.subagent)
        .filter_map(|member| member.status.latest_turn.as_ref())
        .max_by_key(|turn| turn.created_at)?;
    let rails: Vec<_> = members
        .clone()
        .map(|member| project_chat_rail_status(member.status.latest_turn.as_ref()))
        .collect();
    let states = || {
        members.clone().filter_map(|member| {
            let lifecycle = member.lifecycle.as_deref()?;
            Some(SubagentUiState::from_sagerun(
                lifecycle,
                member.wait_reason.as_deref(),
            ))
        })
    };
    let waiting = rails
        .iter()
        .find(|rail| rail.status == RailSessionStatus::Waiting)
        .and_then(|rail| rail.attention)
        .or_else(|| {
            states()
                .any(|state| state == SubagentUiState::WaitingSpawnApproval)
                .then_some(RailAttention::Approval)
        });
    let working = rails
        .iter()
        .any(|rail| rail.status == RailSessionStatus::Working)
        || states().any(SubagentUiState::is_active);
    let rail = if working {
        ChatRailStatusViewModel::new(RailSessionStatus::Working, None)
    } else {
        project_chat_rail_status(Some(latest))
    };
    Some(rail.with_open_request(waiting))
}
