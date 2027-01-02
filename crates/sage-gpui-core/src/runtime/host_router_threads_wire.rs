//! Wire decoding helpers for remote thread listings, members, subthreads, and sending marks.

use std::collections::HashSet;

use sage_acp_protocol::contract::SafeText;
use sage_acp_service::SubthreadView;
use sage_acp_store::{ChatStatus, ListedThread, ThreadMember, TurnStatus};
use sage_core::error::AppResult;
use sage_host_protocol::rpc::{HostResponse, WireThreadMember};

use crate::runtime::read_error;

pub fn listed_threads_from_bootstrap(
    snap: &sage_domain::project::BootstrapSnapshot,
) -> Vec<ListedThread> {
    let mut out = Vec::new();
    for container in snap.projects.iter().chain(&snap.unscoped_chats) {
        let project_name = (!container.name.trim().is_empty()).then(|| container.name.clone());
        for chat in &container.rail_chats {
            let updated = chat.updated_at.or(chat.finished_at).unwrap_or(0);
            out.push(ListedThread {
                project_id: container.id.clone(),
                project_name: project_name.clone(),
                thread_id: chat.id.clone(),
                title: chat.title.clone(),
                updated_at: updated,
                pinned: chat.pinned,
                binding_id: chat.last_binding_id.clone(),
                created_at: updated,
                parent_chat_id: chat.parent_chat_id.clone(),
            });
        }
    }
    out
}

/// Side threads whose main chat is listed too belong to its row.
pub(crate) fn split_side_threads(
    threads: Vec<ListedThread>,
) -> (Vec<ListedThread>, Vec<ListedThread>) {
    let listed: HashSet<_> = threads.iter().map(|it| it.thread_id.clone()).collect();
    let is_side = |thread: &ListedThread| {
        let parent = thread.parent_chat_id.as_ref();
        parent.is_some_and(|parent| listed.contains(parent))
    };
    threads.into_iter().partition(|thread| !is_side(thread))
}

pub(super) fn decode_thread_members(
    resp: AppResult<HostResponse>,
) -> Result<Vec<ThreadMember>, String> {
    match resp.map_err(read_error)? {
        HostResponse::ThreadMembers(list) => Ok(list.into_iter().map(from_wire_member).collect()),
        _ => Err("unexpected LoadThreadMembers response".into()),
    }
}

pub(in crate::runtime) fn from_wire_listed_thread(
    t: sage_host_protocol::rpc::WireListedThread,
) -> ListedThread {
    ListedThread {
        project_id: t.project_id,
        project_name: t.project_name,
        thread_id: t.thread_id,
        title: t.title,
        updated_at: t.updated_at,
        pinned: t.pinned,
        binding_id: t.binding_id,
        created_at: t.created_at,
        parent_chat_id: t.parent_chat_id,
    }
}

pub(in crate::runtime) fn from_wire_member(m: WireThreadMember) -> ThreadMember {
    let clean = m.title.replace('\0', "");
    let title = SafeText::new("title", sage_core::text::clip_utf8(&clean, 8192).to_owned())
        .unwrap_or_else(|_| SafeText::new("title", String::new()).expect("empty title"));
    let latest_turn = m.latest_turn.map(|t| TurnStatus {
        state: t.state,
        updated_at: t.updated_at,
        created_at: t.created_at,
        terminal_at: t.terminal_at,
        sign_in: t.sign_in,
        background: t.background,
        interrupted_on_close: t.interrupted_on_close,
        terminal_reason: t.terminal_reason,
    });
    ThreadMember {
        thread_id: m.thread_id,
        parent_chat_id: m.parent_chat_id,
        subagent: m.subagent,
        created_at: m.created_at,
        lifecycle: m.lifecycle,
        wait_reason: m.wait_reason,
        status: ChatStatus {
            project_id: m.project_id,
            chat_id: m.chat_id,
            title,
            latest_turn,
        },
    }
}

pub(super) fn decode_subthreads(resp: AppResult<HostResponse>) -> Vec<SubthreadView> {
    match resp {
        Ok(HostResponse::Subthreads { items_json }) => items_json
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn parse_sending_mark(body: &str) -> Option<(i64, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let since = v["since"].as_i64()?;
    let parts = v["parts"]
        .as_array()?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    Some((since, parts))
}
