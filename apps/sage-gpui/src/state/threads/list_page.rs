//! Reads the threads of this computer and of the chosen one, page by page, and lists the kept rows of the others.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AsyncApp, Context, WeakEntity};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::{HostId, HostInstanceId};

use crate::runtime::BackendRuntime;
use crate::shell::display_chat_title;
use crate::state::{ThreadRow, WorkbenchState};

const PAGE_THREADS: usize = 128;

type LoadedPage = (Vec<ThreadMember>, Vec<String>, HashSet<String>);

fn kept_rows(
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

pub(super) async fn load_threads(
    state: &WeakEntity<WorkbenchState>,
    runtime: BackendRuntime,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let to_read = state
        .update(cx, |state, cx| {
            let list = &mut state.async_refresh.threads.list;
            list.started_at = Some(cx.background_executor().now());
            let changed = list.take_stale();
            let chosen = state.active_host_id();
            let mut read_now = vec![HostId::Local];
            if chosen.is_remote() && state.is_host_connected(&chosen) {
                read_now.push(chosen);
            }
            if changed.is_none() || !read_now.contains(&chosen) {
                state.show_kept_threads(&read_now, cx);
            }
            let list = &state.async_refresh.threads.list;
            let on_host = |host_id: HostId| {
                changed.as_ref().map(|ids| {
                    let elsewhere = |id: &&String| {
                        list.row_of_chat(id)
                            .is_some_and(|row| row.host_id != host_id)
                    };
                    let ids = ids.iter().filter(|id| !elsewhere(id));
                    ids.cloned().collect::<Vec<_>>()
                })
            };
            let hosts = read_now.into_iter().map(|host| (host, on_host(host)));
            hosts.collect::<Vec<_>>()
        })
        .map_err(closed)?;
    let mut failed = None;
    for (host_id, only) in to_read {
        if only.as_ref().is_some_and(Vec::is_empty) {
            continue;
        }
        match load_threads_of(host_id, only, state, &runtime, cx).await {
            Err(_) if host_id.is_remote() => state
                .update(cx, |state, cx| {
                    state.show_kept_threads(&[HostId::Local], cx);
                })
                .map_err(closed)?,
            read => failed = failed.or(read.err()),
        }
    }
    failed.map_or(Ok(()), Err)
}

impl WorkbenchState {
    fn show_kept_threads(&mut self, read_now: &[HostId], cx: &mut Context<Self>) {
        let mut kept = Vec::new();
        for host_id in self.all_known_hosts() {
            if let HostId::Remote(iid) = host_id
                && !read_now.contains(&host_id)
            {
                let offline = !self.is_host_connected(&host_id);
                kept.extend(kept_rows(&self.hosts.cached_threads, iid, offline));
            }
        }
        kept.retain(|row| self.lists_thread(&row.thread));
        self.update_thread_list(cx, |list| list.apply_kept(read_now, kept));
    }

    fn lists_thread(&self, thread: &ListedThread) -> bool {
        !is_untouched_draft(thread) || self.holds_unsent_content(&thread.thread_id)
    }
}

async fn load_threads_of(
    host_id: HostId,
    only: Option<Vec<String>>,
    state: &WeakEntity<WorkbenchState>,
    runtime: &BackendRuntime,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let (rt, ids) = (runtime.clone(), only.clone());
    let listed = cx
        .background_executor()
        .spawn(async move { rt.list_threads_for_host(host_id, ids.as_deref()) });
    let mut listed = listed.await?;
    let threads = state
        .update(cx, |state, cx| {
            listed.retain(|thread| state.lists_thread(thread));
            let threads: Vec<_> = listed
                .iter()
                .map(|thread| (thread.project_id.clone(), thread.thread_id.clone()))
                .collect();
            state.update_thread_list(cx, |list| {
                list.apply_listed(host_id, only.as_deref(), listed)
            });
            threads
        })
        .map_err(closed)?;
    let mut failed = None;
    for page in threads.chunks(PAGE_THREADS) {
        let (rt, page) = (runtime.clone(), page.to_vec());
        let loaded = cx
            .background_executor()
            .spawn(async move { load_page(&rt, host_id, &page) })
            .await;
        let (members, reopened, unread) = match loaded {
            Ok(page) => page,
            Err(_) if host_id.is_remote() => break,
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
                if let HostId::Remote(iid) = host_id {
                    state.update_cached_remote_thread_members(iid, &members);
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
