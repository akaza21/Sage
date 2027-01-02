use std::cmp::Reverse;
use std::collections::HashMap;

use sage_acp_store::OpenRequest;
use sage_domain::harness::HarnessBrand;
use sage_host_protocol::id::HostId;
use sage_host_protocol::route::HostConnectionState;
use sage_ui_model::{HarnessMark, RailSessionStatus};

pub(super) use super::recent::is_during;
use super::recent::{
    is_out_of_reach, no_project, project_name, recent_threads, subagent_state, threads_in_inbox,
    waits_to_start_subagent,
};
use sage_domain::chat::display_chat_title;
use sage_gpui_chat::agent::{chat_brands, resolve_chat_brand};
use sage_gpui_chat::requests::RequestCard;

use crate::shell::chat_search_text::first_line;
use crate::surface::host_filter::HostFilter;
use sage_gpui_core::state::{WorkbenchState, is_unsent_key};
use sage_gpui_core::ui::Status;

const MAX_SUBAGENTS: usize = 6;
pub(super) const SHORT_LIST: usize = 3;

#[derive(Clone, PartialEq)]
pub(super) struct ThreadRow {
    pub id: String,
    pub opens: String,
    pub project_id: Option<String>,
    pub project: String,
    pub host_id: HostId,
    pub host_name: String,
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
        host_id: HostId,
        request: Box<OpenRequest>,
        card: Box<RequestCard>,
        thread: ThreadRow,
    },
    Result(ThreadRow),
}

fn opening_line(text: &str) -> String {
    let line = first_line(text);
    let goes_on = text.trim().contains('\n') && !line.ends_with('…');
    format!("{line}{}", if goes_on { " …" } else { "" })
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
            Self::Request { card, .. } => card.line(),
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
    pub host_id: HostId,
    pub host_connected: bool,
    pub in_inbox: Option<usize>,
    pub inbox: Vec<InboxItem>,
    pub running: Vec<ThreadRow>,
    pub results: Vec<ThreadRow>,
}

impl NowModel {
    pub(super) fn build(
        s: &WorkbenchState,
        shown: HostFilter,
        read_marks: Option<&HashMap<String, i64>>,
    ) -> Self {
        let host_id = s.active_host_id();
        let connection = s.host_connection_state(&host_id);
        let is_tried_again = s.bootstrap_error.is_some()
            && connection.is_some_and(HostConnectionState::is_connecting);
        let mut model = Self {
            ready: s.bootstrap_loaded
                && !is_tried_again
                && s.open_requests.loaded
                && read_marks.is_some(),
            has_threads: shown != HostFilter::All || s.has_threads(),
            error: s.bootstrap_error.clone().filter(|_| !is_tried_again),
            scope: match s.projects.as_slice() {
                [project] => project.name.clone(),
                _ => "All projects".to_owned(),
            },
            host_id,
            host_connected: s.is_host_connected(&host_id),
            in_inbox: threads_in_inbox(s, shown),
            ..Self::default()
        };
        let brands = chat_brands(s);
        for (project, chat) in recent_threads(s, shown) {
            let summary = s.thread_summary(&chat.id);
            let error = s.thread_load_error(&chat.id);
            let is_out_of_reach = is_out_of_reach(s, &chat.id);
            model.ready &= summary.is_some() || error.is_some() || is_out_of_reach;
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
            } else if is_out_of_reach {
                Status::Waiting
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
            let thread_host = s.host_id_for_thread(&chat.id);
            let row = ThreadRow {
                id: chat.id.clone(),
                opens: match status {
                    Status::Running => s.chat_that(RailSessionStatus::Working, &chat.id),
                    Status::NeedsInput => s.chat_that(RailSessionStatus::Waiting, &chat.id),
                    _ => s.chat_to_open(&chat.id, None),
                },
                project_id: Some(project.to_owned()),
                project: project_name(s, thread_host, project),
                host_id: thread_host,
                host_name: s.host_display_name(&thread_host),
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
                    (None, Some(result)) => opening_line(&result.text),
                    _ if is_out_of_reach => "Not loaded".to_owned(),
                    _ if status == Status::Running => "Working".to_owned(),
                    _ if error.is_some() => "The latest result could not be read.".to_owned(),
                    _ => String::new(),
                },
                brand: resolve_chat_brand(&chat, &brands, s.harnesses_on(thread_host)),
                status,
                unread,
                at: match status {
                    Status::Running => summary.and_then(|summary| summary.started_at),
                    _ => chat.finished_at.or(chat.updated_at),
                },
                subagents: summary.map_or_else(Vec::new, |summary| {
                    let delegated = summary.delegated_subagents.iter().map(|subagent| {
                        let state = subagent_state(subagent);
                        (&subagent.subthread_id, &subagent.title, state)
                    });
                    let native = summary.native_subagents.iter();
                    let native = native.map(|agent| (&agent.item_id, &agent.label, agent.state));
                    delegated
                        .chain(native)
                        .filter(|(_, _, state)| state.is_active())
                        .take(MAX_SUBAGENTS)
                        .map(|(id, title, state)| {
                            (id.clone(), title.clone(), Status::of_subagent(state))
                        })
                        .collect()
                }),
            };
            let listed = started || error.is_some() || is_out_of_reach;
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
            let bg_owner = s.hosts.workspaces.iter().find_map(|(&hid, ws)| {
                ws.projects
                    .iter()
                    .chain(&ws.unscoped_chats)
                    .find(|p| p.rail_chats.iter().any(|c| c.id == *key))
                    .map(|p| (hid, p.id.clone(), p.name.clone()))
            });
            let (row_host, row_pid, row_proj) = match bg_owner {
                Some((hid, pid, name)) => (hid, Some(pid), name),
                None => (host_id, None, "New thread".to_owned()),
            };
            if !shown.shows(row_host) {
                continue;
            }
            model.running.push(ThreadRow {
                id: key.clone(),
                opens: key.clone(),
                project_id: row_pid,
                project: row_proj,
                host_id: row_host,
                host_name: s.host_display_name(&row_host),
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
        let waiting = s
            .all_waiting_open_requests()
            .into_iter()
            .filter(|(req_host, _)| shown.shows(*req_host))
            .filter_map(|(req_host, request)| {
                let card = RequestCard::new_for_host(s, req_host, request)?;
                let thread_id = request.thread_chat_id.as_str();
                let thread = ThreadRow {
                    id: thread_id.to_owned(),
                    opens: s.chat_to_open(thread_id, Some(request)),
                    project_id: Some(request.item.project_id.as_str().to_owned()),
                    project: card.project.clone().unwrap_or_else(no_project),
                    host_id: req_host,
                    host_name: s.host_display_name(&req_host),
                    title: card.title.clone(),
                    line: String::new(),
                    brand: None,
                    status: Status::NeedsInput,
                    unread: true,
                    at: Some(request.item.created_at),
                    subagents: Vec::new(),
                };
                Some(InboxItem::Request {
                    host_id: req_host,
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

    pub(super) const fn shows_columns(&self) -> bool {
        self.error.is_none()
            || !(self.inbox.is_empty() && self.running.is_empty() && self.results.is_empty())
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
