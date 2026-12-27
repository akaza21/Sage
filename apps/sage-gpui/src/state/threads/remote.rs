use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AsyncApp, Context, WeakEntity};
use sage_acp_store::ThreadMember;
use sage_host_protocol::id::{HostId, HostInstanceId};

use super::MAX_THREADS_PER_CALL;
use crate::runtime::BackendRuntime;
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
            if read_remote_threads(&this, cx, &rt, iid, &project_id, vec![thread_id]).await {
                let _ = this.update(cx, |s, cx| {
                    s.schedule_background_host_rail_refresh(HostId::Remote(iid), cx);
                });
            }
        })
        .detach();
    }

    pub(in crate::state) fn keep_listed_remote_threads(&mut self, iid: HostInstanceId) {
        let rows = self.thread_list().rows().iter();
        let listed: Vec<_> = rows
            .filter(|row| row.host_id == HostId::Remote(iid))
            .cloned()
            .collect();
        if !listed.is_empty() {
            self.hosts.cached_threads.insert(iid, listed);
        }
    }

    pub(in crate::state) fn load_unread_remote_threads(
        &self,
        iid: HostInstanceId,
        cx: &mut Context<Self>,
    ) {
        let mut unread: HashMap<String, Vec<String>> = HashMap::new();
        for row in self.hosts.cached_threads.get(&iid).into_iter().flatten() {
            if !row.loaded {
                let threads = unread.entry(row.thread.project_id.clone()).or_default();
                threads.push(row.thread.thread_id.clone());
            }
        }
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            for (project_id, threads) in unread {
                for page in threads.chunks(MAX_THREADS_PER_CALL) {
                    read_remote_threads(&this, cx, &rt, iid, &project_id, page.to_vec()).await;
                }
            }
        })
        .detach();
    }

    pub(crate) fn update_cached_remote_thread_members(
        &mut self,
        iid: HostInstanceId,
        members: &[ThreadMember],
    ) -> bool {
        let Some(rows) = self.hosts.cached_threads.get_mut(&iid) else {
            return false;
        };
        let thread_ids: HashSet<&str> = members.iter().map(|m| m.thread_id.as_str()).collect();
        let unread = HashSet::new();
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
            let updated = row.with_member_refs(&matching, &unread);
            if updated != **row {
                *row = Arc::new(updated);
                changed = true;
            }
        }
        changed
    }
}

async fn read_remote_threads(
    state: &WeakEntity<WorkbenchState>,
    cx: &mut AsyncApp,
    runtime: &BackendRuntime,
    iid: HostInstanceId,
    project_id: &str,
    thread_ids: Vec<String>,
) -> bool {
    let host_id = HostId::Remote(iid);
    let members = runtime.load_thread_members_on_host(host_id, project_id, thread_ids);
    let Ok(members) = members.await else {
        return false;
    };
    let updated = state.update(cx, |s, cx| {
        let changed = s.update_cached_remote_thread_members(iid, &members);
        if changed {
            s.async_refresh.threads.all_changed();
            s.ensure_thread_list(cx);
            cx.notify();
        }
        changed
    });
    updated.unwrap_or(false)
}
