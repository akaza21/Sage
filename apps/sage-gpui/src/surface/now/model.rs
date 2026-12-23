use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_service::SubthreadView;
use sage_acp_store::OpenRequest;
use sage_core::text::clip_utf8;
use sage_domain::harness::HarnessBrand;
use sage_domain::project::AgentRailChat;
use sage_ui_model::{HarnessMark, RailSessionStatus, SubagentUiState};

use super::super::threads::filter::ThreadFilter;
use crate::agent::{chat_brands, resolve_chat_brand};
use crate::requests::RequestCard;
use crate::shell::{clean_search_snippet_markdown, display_chat_title};
use crate::state::{MAX_THREADS_PER_CALL, ThreadSummary, WorkbenchState, is_unsent_key};
use crate::ui::Status;

const MAX_LINE_BYTES: usize = 240;
const MAX_SUBAGENTS: usize = 6;
pub(super) const SHORT_LIST: usize = 3;

#[derive(Clone, PartialEq)]
pub(super) struct ThreadRow {
    pub id: String,
    pub project_id: Option<String>,
    pub project: String,
    pub title: String,
    pub line: String,
    pub brand: Option<HarnessBrand>,
    pub status: Status,
    pub unread: bool,
    pub at: Option<i64>,
    pub subagents: Vec<(String, String, Status)>,
}

#[derive(Clone, PartialEq)]
pub(super) enum InboxItem {
    Request {
        request: Box<OpenRequest>,
        card: Box<RequestCard>,
        thread: ThreadRow,
    },
    Result(ThreadRow),
}

impl InboxItem {
    pub(super) fn key(&self) -> &str {
        match self {
            Self::Request { request, .. } => request.request_id.as_str(),
            Self::Result(thread) => &thread.id,
        }
    }

    pub(super) fn thread(&self) -> &ThreadRow {
        match self {
            Self::Request { thread, .. } | Self::Result(thread) => thread,
        }
    }

    pub(super) fn headline(&self) -> String {
        match self {
            Self::Request { card, .. } => card.question.clone(),
            Self::Result(thread) if thread.line.is_empty() => thread.title.clone(),
            Self::Result(thread) => thread.line.clone(),
        }
    }

    pub(super) fn next_line(&self) -> String {
        match self {
            Self::Request { card, .. } if card.takes_reply && !card.context.is_empty() => {
                let asked = clip_utf8(card.context.trim_start(), MAX_LINE_BYTES);
                let asked = asked.lines().next().unwrap_or_default();
                format!("{}: {asked}", card.question)
            }
            _ => self.headline(),
        }
    }

    pub(super) const fn order(&self) -> InboxOrder {
        match self {
            Self::Request { .. } => InboxOrder::Request,
            Self::Result(thread) if thread.unread => InboxOrder::New,
            Self::Result(_) => InboxOrder::Seen,
        }
    }

    pub(super) fn mark(&self) -> Option<HarnessMark> {
        match self {
            Self::Request { card, .. } => Some(card.mark),
            Self::Result(thread) => thread.brand.map(HarnessMark::Brand),
        }
    }

    pub(super) fn at(&self) -> i64 {
        match self {
            Self::Request { request, .. } => request.item.created_at,
            Self::Result(thread) => thread.at.unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum InboxOrder {
    Request,
    New,
    Seen,
}

#[derive(Default, PartialEq)]
pub(super) struct NowModel {
    pub ready: bool,
    pub has_threads: bool,
    pub error: Option<String>,
    pub scope: String,
    pub device: String,
    pub in_inbox: Option<usize>,
    pub inbox: Vec<InboxItem>,
    pub running: Vec<ThreadRow>,
    pub results: Vec<ThreadRow>,
}

impl NowModel {
    pub(super) fn build(s: &WorkbenchState, read_marks: Option<&HashMap<String, i64>>) -> Self {
        let mut model = Self {
            ready: s.bootstrap_loaded && read_marks.is_some(),
            has_threads: s.has_threads(),
            error: s.bootstrap_error.clone(),
            scope: match s.projects.as_slice() {
                [project] => project.name.clone(),
                _ => "All projects".to_owned(),
            },
            device: s.local_device_name().to_owned(),
            in_inbox: threads_in_inbox(s),
            ..Self::default()
        };
        let brands = chat_brands(s);
        for (project, chat) in recent_threads(s) {
            let summary = s.thread_summary(&chat.id);
            let error = s.thread_load_error(&chat.id);
            model.ready &= summary.is_some() || error.is_some();
            let send_error = s
                .last_send_errors
                .get(&chat.id)
                .filter(|_| !s.done_chat_ids.contains(&chat.id));
            let unsent = send_error.and_then(|_| {
                let drafts = s.restored_drafts.get(&chat.id);
                drafts.or_else(|| s.composer_drafts.get(&chat.id))
            });
            let status = if s.pending_send_turns.contains_key(&chat.id) {
                Status::Running
            } else if send_error.is_some() {
                Status::Failed
            } else if let Some(status) = s.thread_status(&chat.id) {
                status
            } else if error.is_some() {
                Status::Review
            } else {
                continue;
            };
            let started = summary.and_then(|summary| summary.rail).is_some();
            let unread = send_error.is_some()
                || (s.thread_of_chat(&chat.id)).is_some_and(|row| {
                    row.thread.thread_id == chat.id
                        && row.side_chats.iter().any(|side| side.work.unread)
                })
                || read_marks.is_some_and(|marks| {
                    let read_through = marks.get(&chat.id).copied().unwrap_or_default();
                    let rail = summary.and_then(|summary| summary.rail);
                    rail.is_none_or(|rail| rail.status != RailSessionStatus::Idle)
                        && chat.finished_at.is_some_and(|at| read_through < at)
                });
            let row = ThreadRow {
                id: chat.id.clone(),
                project_id: Some(project.to_owned()),
                project: project_name(s, project),
                title: match unsent {
                    Some(prompt) if !started => first_line(prompt),
                    _ => display_chat_title(&chat.title),
                },
                line: match (
                    send_error,
                    summary.and_then(|summary| summary.result.as_ref()),
                ) {
                    _ if status == Status::Running && !started => "Starting…".to_owned(),
                    (Some(send_error), _) => send_error.clone(),
                    (None, Some(result)) => first_line(&result.text),
                    _ if status == Status::Running => "Working".to_owned(),
                    _ if error.is_some() => "The latest result could not be read.".to_owned(),
                    _ => String::new(),
                },
                brand: resolve_chat_brand(&chat, &brands, &s.harnesses),
                status,
                unread,
                at: match status {
                    Status::Running => summary.and_then(|summary| summary.started_at),
                    _ => chat.finished_at.or(chat.updated_at),
                },
                subagents: summary.map_or_else(Vec::new, |summary| {
                    summary
                        .delegated_subagents
                        .iter()
                        .map(|subagent| {
                            let state = subagent_state(subagent);
                            (subagent.subthread_id.clone(), subagent.title.clone(), state)
                        })
                        .filter(|(_, _, state)| state.is_active())
                        .take(MAX_SUBAGENTS)
                        .map(|(id, title, state)| (id, title, subagent_status(state)))
                        .collect()
                }),
            };
            let listed = started || error.is_some();
            match status {
                Status::Running => model.running.push(row),
                Status::NeedsInput if waits_to_start_subagent(summary) => {
                    model.inbox.push(InboxItem::Result(ThreadRow {
                        line: "Wants to start a subagent. Open it to answer.".to_owned(),
                        unread: true,
                        ..row
                    }));
                }
                Status::NeedsInput => {}
                Status::Review | Status::Failed if listed || send_error.is_some() => {
                    model.inbox.push(InboxItem::Result(row));
                }
                _ if listed => model.results.push(row),
                _ => {}
            }
        }
        for (key, pending) in &s.pending_send_turns {
            let listed = model.running.iter().any(|row| &row.id == key);
            if listed || (!is_unsent_key(key) && s.strict_project_id_for_chat(key).is_some()) {
                continue;
            }
            model.running.push(ThreadRow {
                id: key.clone(),
                project_id: None,
                project: "New thread".to_owned(),
                title: first_line(&pending.display_text),
                line: "Starting…".to_owned(),
                brand: None,
                status: Status::Running,
                unread: false,
                at: Some(pending.created_at_ms),
                subagents: Vec::new(),
            });
        }
        model.running.sort_by_key(|row| Reverse(row.at));
        model.results.sort_by_key(|row| Reverse(row.at));
        model
            .inbox
            .sort_by_key(|item| (item.order(), Reverse(item.at())));
        let waiting = s.open_requests.waiting().filter_map(|request| {
            let card = RequestCard::new(s, request)?;
            let thread = ThreadRow {
                id: request.thread_chat_id.as_str().to_owned(),
                project_id: Some(request.item.project_id.as_str().to_owned()),
                project: card.project.clone().unwrap_or_else(no_project),
                title: card.title.clone(),
                line: String::new(),
                brand: None,
                status: Status::NeedsInput,
                unread: true,
                at: Some(request.item.created_at),
                subagents: Vec::new(),
            };
            Some(InboxItem::Request {
                request: Box::new(request.clone()),
                card: Box::new(card),
                thread,
            })
        });
        let mut waiting: Vec<_> = waiting.collect();
        waiting.sort_by_key(InboxItem::at);
        waiting.append(&mut model.inbox);
        model.inbox = waiting;
        model.has_threads |= !model.running.is_empty() || !model.inbox.is_empty();
        model
    }

    pub(super) fn only_running(&self) -> Option<&ThreadRow> {
        match self.running.as_slice() {
            [thread] if self.ready && self.inbox.is_empty() && self.results.is_empty() => {
                Some(thread)
            }
            _ => None,
        }
    }

    pub(super) fn finished_during(&self, gone: (i64, i64)) -> usize {
        let queued = self.inbox.iter().filter_map(|item| match item {
            InboxItem::Result(thread) => Some(thread),
            InboxItem::Request { .. } => None,
        });
        queued
            .chain(&self.results)
            .filter(|thread| thread.status != Status::NeedsInput)
            .filter(|thread| thread.at.is_some_and(|at| is_during(at, gone)))
            .count()
    }
}

pub(in crate::surface) fn threads_in_inbox(s: &WorkbenchState) -> Option<usize> {
    let threads = s.thread_list();
    let waiting = |row: &&Arc<_>| {
        let status = s.listed_thread_status(row);
        ThreadFilter::Inbox.shows(status) || status.is_none() && s.failed_to_send(row)
    };
    let count = threads.rows().iter().filter(waiting).count();
    threads.loaded().then_some(count)
}

pub(super) fn is_during(at: i64, (left_at, back_at): (i64, i64)) -> bool {
    left_at < at && at <= back_at
}

pub(super) fn recent_threads(s: &WorkbenchState) -> Vec<(&str, Cow<'_, AgentRailChat>)> {
    let mut listed: HashMap<&str, _> = s
        .thread_list()
        .rows()
        .iter()
        .map(|row| (row.thread.thread_id.as_str(), row))
        .collect();
    let rank = |row: &Arc<_>| match s.listed_thread_status(row) {
        status if ThreadFilter::Running.shows(status) => 0,
        status if ThreadFilter::Inbox.shows(status) => 1,
        Some(_) => 2,
        None => 3,
    };
    let in_other_threads: HashSet<&str> = (s.thread_list().rows().iter())
        .flat_map(|row| {
            row.chat_ids
                .iter()
                .filter(|id| **id != row.thread.thread_id)
        })
        .map(String::as_str)
        .collect();
    let in_sidebar = s
        .all_chat_containers()
        .flat_map(|project| project.rail_chats.iter().map(move |chat| (project, chat)))
        .filter(|(_, chat)| {
            s.is_started_thread(chat)
                && (!in_other_threads.contains(&*chat.id)
                    || s.last_send_errors.contains_key(&chat.id)
                    || s.pending_send_turns.contains_key(&chat.id))
        });
    let mut threads: Vec<_> = in_sidebar
        .map(|(project, chat)| {
            let rank = listed.remove(chat.id.as_str()).map_or(0, rank);
            (rank, project.id.as_str(), Cow::Borrowed(chat))
        })
        .collect();
    let older = listed.into_values().map(|row| (rank(row), row));
    let older = older.filter(|(rank, _)| *rank < 2);
    threads.extend(older.map(|(rank, row)| {
        let thread = &row.thread;
        let chat = AgentRailChat {
            id: thread.thread_id.clone(),
            title: thread.title.clone(),
            pinned: thread.pinned,
            position: 0,
            status: None,
            updated_at: Some(thread.updated_at),
            finished_at: Some(row.settled_at),
            last_binding_id: thread.binding_id.clone(),
            active_subagent_count: 0,
        };
        (rank, thread.project_id.as_str(), Cow::Owned(chat))
    }));
    threads.sort_by_key(|(rank, _, chat)| (*rank, Reverse(chat.updated_at)));
    let mut done = threads.split_off(threads.partition_point(|(rank, ..)| *rank < 2));
    threads.truncate(MAX_THREADS_PER_CALL - done.len().min(SHORT_LIST));
    done.truncate(MAX_THREADS_PER_CALL - threads.len());
    threads.append(&mut done);
    let threads = threads.into_iter();
    threads.map(|(_, project, chat)| (project, chat)).collect()
}

fn project_name(s: &WorkbenchState, project_id: &str) -> String {
    s.projects
        .iter()
        .find(|project| project.id == project_id)
        .map_or_else(no_project, |project| project.name.clone())
}

fn no_project() -> String {
    "No project".to_owned()
}

fn waits_to_start_subagent(summary: Option<&Arc<ThreadSummary>>) -> bool {
    summary.is_some_and(|summary| {
        summary
            .delegated_subagents
            .iter()
            .any(|subagent| subagent_state(subagent) == SubagentUiState::WaitingSpawnApproval)
    })
}

fn subagent_state(subagent: &SubthreadView) -> SubagentUiState {
    SubagentUiState::from_sagerun(
        subagent.state.as_str(),
        subagent.wait_reason.map(|reason| reason.as_str()),
    )
}

fn subagent_status(state: SubagentUiState) -> Status {
    match state {
        SubagentUiState::WaitingSpawnApproval
        | SubagentUiState::WaitingApproval
        | SubagentUiState::WaitingInput => Status::NeedsInput,
        SubagentUiState::Queued => Status::Waiting,
        _ => Status::Running,
    }
}

pub(in crate::surface) fn first_line(text: &str) -> String {
    let start = clip_utf8(text.trim_start(), MAX_LINE_BYTES * 4);
    let line = start.lines().find(|line| !line.trim().is_empty());
    let clean = clean_search_snippet_markdown(line.unwrap_or_default());
    clip_utf8(&clean, MAX_LINE_BYTES).to_owned()
}
