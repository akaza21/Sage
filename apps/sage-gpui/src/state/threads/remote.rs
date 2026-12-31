use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AsyncApp, Context, WeakEntity};
use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::{HostId, HostInstanceId};

use super::list::{retry_wait, unread_chats};
use super::{MAX_THREADS_PER_CALL, ThreadRow};
use crate::runtime::{BackendRuntime, split_side_threads};
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(in crate::state) fn refresh_background_remote_thread(
        &mut self,
        iid: HostInstanceId,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let known_thread_id = self.hosts.cached_threads.get(&iid).and_then(|rows| {
            rows.iter()
                .find(|r| r.thread.thread_id == chat_id || r.chat_ids.iter().any(|c| c == &chat_id))
                .map(|r| r.thread.thread_id.clone())
        });
        let Some(thread_id) = known_thread_id else {
            self.spawn_remote_resync(iid, cx);
            return;
        };
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            if read_remote_threads_batch(&this, cx, &rt, iid, vec![(project_id, thread_id)]).await
                == Ok(true)
            {
                let _ = this.update(cx, |s, cx| {
                    s.schedule_background_host_rail_refresh(HostId::Remote(iid), cx);
                });
            }
        })
        .detach();
    }

    pub(in crate::state) fn keep_listed_remote_threads(&mut self, iid: HostInstanceId) {
        let rows = self.thread_list().raw_rows().iter();
        let listed: Vec<_> = rows
            .filter(|row| row.host_id == HostId::Remote(iid))
            .cloned()
            .collect();
        if !listed.is_empty() {
            self.hosts.cached_threads.insert(iid, listed);
        }
    }

    pub(in crate::state) fn load_unread_remote_threads(
        &mut self,
        iid: HostInstanceId,
        cx: &mut Context<Self>,
    ) {
        let mut unread: Vec<(String, String)> = Vec::new();
        for row in self.hosts.cached_threads.get(&iid).into_iter().flatten() {
            if !row.loaded {
                unread.push((row.thread.project_id.clone(), row.thread.thread_id.clone()));
            }
        }
        if unread.is_empty() {
            return;
        }
        let mut pages: Vec<Vec<(String, String)>> = unread
            .chunks(MAX_THREADS_PER_CALL)
            .map(<[(String, String)]>::to_vec)
            .collect();
        let rt = self.runtime.clone();
        let read = cx.spawn(async move |this, cx| {
            for failed_before in 0.. {
                let mut failed = Vec::new();
                for page in pages {
                    let read = read_remote_threads_batch(&this, cx, &rt, iid, page.clone()).await;
                    if read.is_err() {
                        failed.push(page);
                    }
                }
                pages = failed;
                let host_id = HostId::Remote(iid);
                let connected = this.read_with(cx, |s, _| s.is_host_connected(&host_id));
                if pages.is_empty() || !connected.unwrap_or(false) {
                    return;
                }
                let wait = retry_wait(failed_before);
                cx.background_executor().timer(wait).await;
            }
        });
        self.hosts.thread_reads.insert(iid, read);
    }

    pub(in crate::state) fn mark_remote_chat(&mut self, chat_id: &str, unread: bool) {
        self.async_refresh.threads.list.mark_chat(chat_id, unread);
        self.hosts.cached_threads.mark_chat(None, chat_id, unread);
    }

    pub(crate) fn update_cached_remote_thread_members(
        &mut self,
        iid: HostInstanceId,
        members: &[ThreadMember],
        unread: &HashSet<String>,
    ) -> bool {
        let thread_ids: HashSet<&str> = members.iter().map(|m| m.thread_id.as_str()).collect();
        self.hosts.cached_threads.update_host_rows(iid, |rows| {
            let mut changed = false;
            for row in rows.iter_mut() {
                if !thread_ids.contains(row.thread.thread_id.as_str()) {
                    continue;
                }
                let matching: Vec<&ThreadMember> = members
                    .iter()
                    .filter(|m| m.thread_id == row.thread.thread_id)
                    .collect();
                if matching.is_empty() {
                    continue;
                }
                let updated = row.with_member_refs(&matching, unread);
                if updated != **row {
                    *row = Arc::new(updated);
                    changed = true;
                }
            }
            changed
        })
    }
}

async fn read_remote_threads_batch(
    state: &WeakEntity<WorkbenchState>,
    cx: &mut AsyncApp,
    runtime: &BackendRuntime,
    iid: HostInstanceId,
    project_threads: Vec<(String, String)>,
) -> Result<bool, String> {
    let host_id = HostId::Remote(iid);
    let snap_gen = state
        .read_with(cx, |s, _| {
            s.async_refresh.threads.list.read_marks.generation()
        })
        .unwrap_or(0);
    let batch = runtime
        .load_thread_members_batch_on_host(host_id, project_threads)
        .await?;
    let members = batch.members;
    let rt = runtime.clone();
    let marked = cx.background_executor().spawn(async move {
        let unread = unread_chats(&rt, &members)?;
        Ok::<_, String>((members, unread))
    });
    let (members, mut unread) = marked.await?;
    let updated = state.update(cx, |s, cx| {
        s.async_refresh.threads.list.read_marks.reconcile_page(
            host_id,
            snap_gen,
            &members,
            &mut unread,
            None,
        );
        let changed = s.update_cached_remote_thread_members(iid, &members, &unread);
        if changed {
            s.async_refresh.threads.host_changed(host_id);
            s.ensure_thread_list(cx);
            cx.notify();
        }
        changed
    });
    Ok(updated.unwrap_or(false))
}

pub(in crate::state) fn thread_rows(
    iid: HostInstanceId,
    listed: Vec<ListedThread>,
    before: &HashMap<String, Arc<ThreadRow>>,
) -> Vec<Arc<ThreadRow>> {
    let (threads, mut side_threads) = split_side_threads(listed);
    let mut rows: Vec<_> = threads
        .into_iter()
        .map(|thread| match before.get(&thread.thread_id) {
            Some(row) => row.relisted(thread),
            None => ThreadRow::unloaded_for_host(HostId::Remote(iid), thread),
        })
        .collect();
    side_threads.sort_by_key(|side| side.created_at);
    for side in side_threads {
        let parent = side.parent_chat_id.as_ref();
        let mut holding = rows.iter_mut();
        let row = holding.find(|row| parent.is_some_and(|id| row.chat_ids.contains(id)));
        if let Some(row) = row {
            row.add_side_chat(side.thread_id, side.title);
        }
    }
    rows.into_iter().map(Arc::new).collect()
}
