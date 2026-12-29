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
            let stale = list.take_stale();
            let chosen = state.active_host_id();
            let mut read_now = vec![HostId::Local];
            if chosen.is_remote() && state.is_host_connected(&chosen) {
                read_now.push(chosen);
            }
            if stale.all || !stale.hosts.is_empty() || !read_now.contains(&chosen) {
                state.show_kept_threads(&read_now, cx);
            }
            let list = &state.async_refresh.threads.list;
            let on_host = |host_id: HostId| {
                let elsewhere = |id: &&String| {
                    let mut rows = list
                        .raw_rows()
                        .iter()
                        .filter(|row| row.thread.thread_id == **id);
                    rows.clone().next().is_some() && rows.all(|row| row.host_id != host_id)
                };
                let ids = stale.threads.iter().filter(|id| !elsewhere(id));
                (!stale.covers(host_id)).then(|| ids.cloned().collect::<Vec<_>>())
            };
            let hosts = read_now.into_iter().map(|host| (host, on_host(host)));
            hosts.collect::<Vec<_>>()
        })
        .map_err(closed)?;
    let reads: Vec<_> = to_read
        .into_iter()
        .filter(|(_, only)| only.as_ref().is_none_or(|ids| !ids.is_empty()))
        .map(|(host_id, only)| {
            let (state, runtime) = (state.clone(), runtime.clone());
            let read = cx
                .spawn(async move |cx| load_threads_of(host_id, only, &state, &runtime, cx).await);
            (host_id, read)
        })
        .collect();
    let mut failed = None;
    for (host_id, read) in reads {
        match read.await {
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
        if let HostId::Remote(iid) = self.active_host_id()
            && !read_now.contains(&HostId::Remote(iid))
        {
            self.keep_listed_remote_threads(iid);
        }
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
        !is_untouched_draft(thread)
            || self.holds_unsent_content(&thread.thread_id)
            || self.uses_side_thread_of(&thread.thread_id)
            || self.has_listed_cross_host_partner(&thread.thread_id)
    }

    fn has_live_chat(&self, host_id: HostId, chat_id: &str) -> bool {
        self.thread_list().has_raw_row(host_id, chat_id)
            || self
                .chat_containers_on(host_id)
                .flat_map(|project| &project.rail_chats)
                .any(|chat| chat.id == chat_id)
    }

    fn has_listed_cross_host_partner(&self, thread_id: &str) -> bool {
        let list = self.thread_list();
        if let Some((parent_host, parent_id)) = list.linked_parent_of(thread_id)
            && self.has_live_chat(parent_host, parent_id)
        {
            return true;
        }
        list.linked_children_of(thread_id)
            .iter()
            .any(|(child_host, child_id)| self.has_live_chat(*child_host, child_id))
    }

    fn uses_side_thread_of(&self, thread_id: &str) -> bool {
        let chats = self
            .all_known_hosts()
            .into_iter()
            .flat_map(|host_id| self.chat_containers_on(host_id))
            .flat_map(|project| &project.rail_chats);
        chats
            .filter(|chat| chat.parent_chat_id.as_deref() == Some(thread_id))
            .any(|chat| {
                self.active_chat_id.as_ref() == Some(&chat.id)
                    || self.is_started_thread(chat)
                    || self.holds_unsent_content(&chat.id)
            })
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
    let mut listed = match listed.await {
        Ok(listed) => listed,
        Err(error) => {
            if host_id.is_remote() {
                state
                    .update(cx, |state, cx| state.retry_reading(host_id, only, cx))
                    .map_err(closed)?;
            }
            return Err(error);
        }
    };
    let (threads, child_parents) = state
        .update(cx, |state, cx| {
            listed.retain(|thread| state.lists_thread(thread));
            let threads: Vec<_> = listed
                .iter()
                .map(|thread| (thread.project_id.clone(), thread.thread_id.clone()))
                .collect();
            let child_parents = state.thread_list().child_parent_ids();
            state.update_thread_list(cx, |list| {
                list.apply_listed(host_id, only.as_deref(), listed)
            });
            (threads, child_parents)
        })
        .map_err(closed)?;
    let mut failed = None;
    let mut unanswered = Vec::new();
    for page in threads.chunks(PAGE_THREADS) {
        let (rt, asked, parents) = (runtime.clone(), page.to_vec(), child_parents.clone());
        let loaded = cx
            .background_executor()
            .spawn(async move { load_page(&rt, host_id, &asked, &parents) })
            .await;
        let (members, reopened, unread) = match loaded {
            Ok(page) => page,
            Err(_) if host_id.is_remote() => {
                unanswered.extend(page.iter().map(|(_, thread_id)| thread_id.clone()));
                continue;
            }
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
                    state.update_cached_remote_thread_members(iid, &members, &unread);
                }
                state.update_thread_list(cx, |list| {
                    list.apply_members(host_id, members, &unread) || !reopened.is_empty()
                });
            })
            .map_err(closed)?;
    }
    if host_id.is_remote() {
        state
            .update(cx, |state, cx| {
                if unanswered.is_empty() {
                    state.async_refresh.threads.list.failed_reads = 0;
                } else {
                    state.retry_reading(host_id, Some(unanswered), cx);
                }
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
    child_parents: &HashMap<String, String>,
) -> Result<LoadedPage, String> {
    let mut by_project: HashMap<&str, Vec<&str>> = HashMap::new();
    for (project_id, thread_id) in threads {
        by_project.entry(project_id).or_default().push(thread_id);
    }
    let mut members = Vec::new();
    for (project_id, thread_ids) in by_project {
        members.extend(runtime.load_thread_members_for_host(host_id, project_id, &thread_ids)?);
    }
    let results = members.iter().flat_map(|member| {
        let own = newest_result(member);
        let parent = child_parents
            .get(&member.thread_id)
            .and_then(|parent_id| finished_at(member).map(|at| (parent_id.as_str(), at)));
        own.into_iter().chain(parent)
    });
    let reopened = runtime.settings().reopen_done_before(results);
    let reopened = reopened.map_err(|error| error.to_string())?;
    let unread = unread_chats(runtime, &members)?;
    Ok((members, reopened, unread))
}

pub(in crate::state::threads) fn unread_chats(
    runtime: &BackendRuntime,
    members: &[ThreadMember],
) -> Result<HashSet<String>, String> {
    let marks = runtime.settings().chat_read_marks();
    let marks = marks.map_err(|error| error.to_string())?.marks;
    let read: HashMap<_, _> = marks
        .iter()
        .map(|mark| (mark.chat_id.as_str(), mark.read_through))
        .collect();
    let finished = members
        .iter()
        .filter_map(|member| Some((member.status.chat_id.as_str(), finished_at(member)?)));
    Ok(finished
        .filter(|(id, at)| read.get(id).is_none_or(|read| read < at))
        .map(|(id, _)| id.to_owned())
        .collect())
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
