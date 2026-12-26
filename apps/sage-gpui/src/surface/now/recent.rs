//! Recent-thread ranking, inbox count, and subagent status helpers for `NowModel`.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_service::SubthreadView;
use sage_domain::project::AgentRailChat;
use sage_ui_model::SubagentUiState;

use super::super::threads::filter::ThreadFilter;
use super::model::SHORT_LIST;
use crate::state::{MAX_THREADS_PER_CALL, ThreadSummary, WorkbenchState};
use crate::ui::Status;

pub(in crate::surface) fn threads_in_inbox(s: &WorkbenchState) -> Option<usize> {
    let threads = s.thread_list();
    let waiting = |row: &&Arc<_>| ThreadFilter::Inbox.shows(s.listed_thread_status(row));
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

pub(super) fn project_name(s: &WorkbenchState, project_id: &str) -> String {
    s.projects
        .iter()
        .find(|project| project.id == project_id)
        .map_or_else(no_project, |project| project.name.clone())
}

pub(super) fn no_project() -> String {
    "No project".to_owned()
}

pub(super) fn waits_to_start_subagent(summary: Option<&Arc<ThreadSummary>>) -> bool {
    summary.is_some_and(|summary| {
        summary
            .delegated_subagents
            .iter()
            .any(|subagent| subagent_state(subagent) == SubagentUiState::WaitingSpawnApproval)
    })
}

pub(super) fn subagent_state(subagent: &SubthreadView) -> SubagentUiState {
    SubagentUiState::from_sagerun(
        subagent.state.as_str(),
        subagent.wait_reason.map(|reason| reason.as_str()),
    )
}

pub(super) fn subagent_status(state: SubagentUiState) -> Status {
    match state {
        SubagentUiState::WaitingSpawnApproval
        | SubagentUiState::WaitingApproval
        | SubagentUiState::WaitingInput => Status::NeedsInput,
        SubagentUiState::Queued => Status::Waiting,
        _ => Status::Running,
    }
}
