use std::cmp::Reverse;
use std::collections::HashMap;

use sage_acp_protocol::intent::user_input::UserInputQuestion;
use sage_acp_store::{ItemContent, OpenRequest};
use sage_core::text::clip_utf8;
use sage_domain::harness::HarnessBrand;
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_ui_model::SubagentUiState;

use crate::agent::{chat_brands, is_chat_unread, is_plan_approval_card, resolve_chat_brand};
use crate::shell::{clean_search_snippet_markdown, display_chat_title};
use crate::state::{MAX_THREADS, PermissionTarget, WorkbenchState, is_unsent_key};
use crate::ui::Status;

const MAX_LINE_BYTES: usize = 240;
const MAX_SUBAGENTS: usize = 6;

#[derive(Clone, PartialEq)]
pub(super) struct ThreadRow {
    pub id: String,
    pub project_id: Option<String>,
    pub project: String,
    pub title: String,
    pub line: String,
    pub brand: Option<HarnessBrand>,
    pub status: Status,
    pub at: Option<i64>,
    pub subagents: Vec<(String, String, Status)>,
}

#[derive(Clone, PartialEq)]
pub(super) enum InboxItem {
    Request {
        request: OpenRequest,
        thread: ThreadRow,
    },
    Result(ThreadRow),
}

impl InboxItem {
    pub(super) fn key(&self) -> &str {
        match self {
            Self::Request { request, .. } => request.item.id.as_str(),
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
            Self::Request { request, .. } => request_title(request),
            Self::Result(thread) if thread.line.is_empty() => thread.title.clone(),
            Self::Result(thread) => thread.line.clone(),
        }
    }

    pub(super) fn at(&self) -> i64 {
        match self {
            Self::Request { request, .. } => request.item.created_at,
            Self::Result(thread) => thread.at.unwrap_or_default(),
        }
    }
}

#[derive(Default, PartialEq)]
pub(super) struct NowModel {
    pub ready: bool,
    pub has_threads: bool,
    pub error: Option<String>,
    pub scope: String,
    pub device: String,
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
            ..Self::default()
        };
        let brands = chat_brands(s);
        let requests = s.open_requests.list();
        let mut threads: HashMap<&str, ThreadRow> = HashMap::new();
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
            let row = ThreadRow {
                id: chat.id.clone(),
                project_id: Some(project.id.clone()),
                project: project_name(s, &project.id),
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
                brand: resolve_chat_brand(chat, &brands, &s.harnesses),
                status,
                at: match status {
                    Status::Running => summary.and_then(|summary| summary.started_at),
                    _ => chat.finished_at.or(chat.updated_at),
                },
                subagents: summary.map_or_else(Vec::new, |summary| {
                    summary
                        .delegated_subagents
                        .iter()
                        .map(|subagent| {
                            let state = SubagentUiState::from_sagerun(
                                subagent.state.as_str(),
                                subagent.wait_reason.map(|reason| reason.as_str()),
                            );
                            (subagent.subthread_id.clone(), subagent.title.clone(), state)
                        })
                        .filter(|(_, _, state)| state.is_active())
                        .take(MAX_SUBAGENTS)
                        .map(|(id, title, state)| (id, title, subagent_status(state)))
                        .collect()
                }),
            };
            let unread = read_marks.is_some_and(|marks| {
                let read_through = marks.get(&chat.id).copied().unwrap_or_default();
                is_chat_unread(
                    chat,
                    summary.and_then(|summary| summary.rail),
                    None,
                    read_through,
                )
            });
            match status {
                Status::Running => model.running.push(row),
                Status::NeedsInput => {
                    threads.insert(&chat.id, row);
                }
                Status::Review | Status::Failed if unread || send_error.is_some() => {
                    model.inbox.push(InboxItem::Result(row));
                }
                _ if started || error.is_some() => {
                    model.results.push(row);
                }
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
                at: Some(pending.created_at_ms),
                subagents: Vec::new(),
            });
        }
        model.running.sort_by_key(|row| Reverse(row.at));
        model.results.sort_by_key(|row| Reverse(row.at));
        model.inbox.sort_by_key(|item| Reverse(item.at()));
        let mut waiting: Vec<InboxItem> = requests
            .iter()
            .filter(|request| PermissionTarget::from_item(&request.item).is_some())
            .map(|request| {
                let thread_id = request.thread_chat_id.as_str();
                InboxItem::Request {
                    request: request.clone(),
                    thread: threads
                        .get(thread_id)
                        .cloned()
                        .unwrap_or_else(|| unlisted_thread(s, request)),
                }
            })
            .collect();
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

    pub(super) fn finished_since(&self, left_at: i64) -> usize {
        let queued = self.inbox.iter().filter_map(|item| match item {
            InboxItem::Result(thread) => Some(thread),
            InboxItem::Request { .. } => None,
        });
        queued
            .chain(&self.results)
            .filter(|thread| thread.at.is_some_and(|at| at > left_at))
            .count()
    }
}

pub(super) fn recent_threads(s: &WorkbenchState) -> Vec<(&ProjectListItem, &AgentRailChat)> {
    let mut threads: Vec<_> = s
        .all_chat_containers()
        .flat_map(|project| project.rail_chats.iter().map(move |chat| (project, chat)))
        .filter(|(_, chat)| s.is_started_thread(chat))
        .collect();
    threads.sort_by_key(|(_, chat)| Reverse(chat.updated_at));
    threads.truncate(MAX_THREADS);
    threads
}

fn project_name(s: &WorkbenchState, project_id: &str) -> String {
    s.projects
        .iter()
        .find(|project| project.id == project_id)
        .map_or_else(|| "No project".to_owned(), |project| project.name.clone())
}

fn unlisted_thread(s: &WorkbenchState, request: &OpenRequest) -> ThreadRow {
    let project_id = request.item.project_id.as_str();
    let id = request.thread_chat_id.as_str();
    let title = s
        .all_chat_containers()
        .flat_map(|project| &project.rail_chats)
        .find(|chat| chat.id == id)
        .map_or_else(
            || "Older thread".to_owned(),
            |chat| display_chat_title(&chat.title),
        );
    ThreadRow {
        id: id.to_owned(),
        project_id: Some(project_id.to_owned()),
        project: project_name(s, project_id),
        title,
        line: String::new(),
        brand: None,
        status: Status::NeedsInput,
        at: Some(request.item.created_at),
        subagents: Vec::new(),
    }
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

fn first_line(text: &str) -> String {
    let start = clip_utf8(text.trim_start(), MAX_LINE_BYTES * 4);
    let line = start.lines().find(|line| !line.trim().is_empty());
    let clean = clean_search_snippet_markdown(line.unwrap_or_default());
    clip_utf8(&clean, MAX_LINE_BYTES).to_owned()
}

fn request_title(request: &OpenRequest) -> String {
    let ItemContent::PermissionRequest {
        label,
        summary,
        user_input,
        is_plan_approval,
        ..
    } = &request.item.content
    else {
        return String::new();
    };
    let label = label.as_str().trim();
    let asked = user_input.as_ref().filter(|input| !input.is_confirmation());
    if let Some(input) = asked {
        return match input.questions.as_slice() {
            [only] => question_title(only),
            _ if label.is_empty() => "Question from agent".to_owned(),
            _ => label.to_owned(),
        };
    }
    if is_plan_approval_card(*is_plan_approval, summary.as_str()) {
        "Review plan".to_owned()
    } else if label.is_empty() {
        "Allow this action?".to_owned()
    } else {
        label.to_owned()
    }
}

pub(super) fn question_title(question: &UserInputQuestion) -> String {
    [question.question.as_str(), question.header.as_str()]
        .into_iter()
        .map(str::trim)
        .find(|text| !text.is_empty())
        .unwrap_or("Question from agent")
        .to_owned()
}
