//! Page-level thread member loading, cached-row cloning, and draft filtering helpers.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::{HostId, HostInstanceId};

use crate::runtime::BackendRuntime;
use crate::shell::display_chat_title;
use crate::state::ThreadRow;

pub(super) type LoadedPage = (Vec<ThreadMember>, Vec<String>, HashSet<String>);

pub(super) fn cached_rows_for_remote(
    cached_map: &HashMap<HostInstanceId, Vec<Arc<ThreadRow>>>,
    iid: HostInstanceId,
    offline: bool,
) -> Vec<Arc<ThreadRow>> {
    cached_map.get(&iid).map_or_else(Vec::new, |cached| {
        cached
            .iter()
            .map(|row| {
                let mut cloned = (**row).clone();
                cloned.host_id = HostId::Remote(iid);
                cloned.offline_cached = offline;
                Arc::new(cloned)
            })
            .collect()
    })
}

pub(super) fn is_untouched_draft(thread: &ListedThread) -> bool {
    thread.binding_id.is_none() && display_chat_title(&thread.title) == "New chat"
}

pub(super) fn load_page(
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
    let read: HashMap<_, _> = marks
        .iter()
        .map(|mark| (mark.chat_id.as_str(), mark.read_through))
        .collect();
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
