//! Reads threads per host using targeted `ListThreads` / keyset paging (`#1396`, `#1426`),
//! 1-RPC cross-project member batching, race-safe read marks (`#1395`), and zero-clone kept rows (`#1398`).

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{AsyncApp, Context, WeakEntity};
use sage_acp_store::{ListedThread, ThreadSummaryCursor};
use sage_host_protocol::id::{HostId, HostInstanceId};

use super::HostPaginationState;
use super::read_marks::load_page;
use crate::runtime::{BackendRuntime, ThreadListPageResult};
use crate::state::threads::{RemoteThreadCache, thread_rows};
use crate::state::{ThreadRow, WorkbenchState};
use sage_domain::chat::display_chat_title;

const FIRST_VISIBLE_PAGE: usize = 50;
const PAGE_THREADS: usize = 128;
const AUTO_HYDRATE_LIMIT: usize = 256;

/// Zero-clone kept-row projection (`#1398`): shares existing `Arc<ThreadRow>` pointers directly.
pub(crate) fn kept_rows(
    cached_map: &RemoteThreadCache,
    iid: HostInstanceId,
) -> Vec<Arc<ThreadRow>> {
    cached_map
        .get(&iid)
        .map_or_else(Vec::new, |cached| cached.iter().map(Arc::clone).collect())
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
                let only = (!stale.covers(host_id)).then(|| ids.cloned().collect::<Vec<_>>());
                (host_id, only, list.host_epoch(host_id))
            };
            read_now.into_iter().map(on_host).collect::<Vec<_>>()
        })
        .map_err(closed)?;
    let reads: Vec<_> = to_read
        .into_iter()
        .filter(|(_, only, _)| only.as_ref().is_none_or(|ids| !ids.is_empty()))
        .map(|(host_id, only, epoch)| {
            let (state, runtime) = (state.clone(), runtime.clone());
            let read = cx.spawn(async move |cx| {
                load_threads_of(host_id, only, epoch, &state, &runtime, cx).await
            });
            (host_id, read)
        })
        .collect();
    let mut failed = None;
    for (host_id, read) in reads {
        match read.await {
            Err(_) if host_id.is_remote() => state
                .update(cx, |state, cx| {
                    state.show_kept_threads(&[HostId::Local], cx)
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
                if self.hosts.cached_threads.is_evicted(&iid) {
                    let restored = self.runtime.kept_remote_threads(iid);
                    self.hosts
                        .cached_threads
                        .insert(iid, thread_rows(iid, restored, &HashMap::new()));
                }
                kept.extend(kept_rows(&self.hosts.cached_threads, iid));
            }
        }
        kept.retain(|row| self.lists_thread(&row.thread));
        self.update_thread_list(cx, |list| list.apply_kept(read_now, kept));
    }

    fn lists_thread(&self, thread: &ListedThread) -> bool {
        !is_untouched_draft(thread)
            || self.holds_unsent_content(&thread.thread_id)
            || self.uses_side_thread_of(&thread.thread_id)
            || self.thread_list().has_cross_host_link(&thread.thread_id)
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
    epoch: u64,
    state: &WeakEntity<WorkbenchState>,
    runtime: &BackendRuntime,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let is_targeted = only.is_some();
    let mut chunks: std::collections::VecDeque<Vec<String>> = only
        .map(|ids| {
            ids.chunks(sage_host_protocol::rpc::MAX_LIST_THREADS_ONLY)
                .map(<[String]>::to_vec)
                .collect()
        })
        .unwrap_or_default();
    let (mut cursor, mut append_page, mut total_listed) = (None, false, 0usize);
    let (mut failed, mut unanswered) = (None, Vec::new());
    loop {
        let chunk = if is_targeted {
            match chunks.pop_front() {
                Some(next) => Some(next),
                None => break,
            }
        } else {
            None
        };
        let limit = (!is_targeted).then_some(if append_page {
            PAGE_THREADS
        } else {
            FIRST_VISIBLE_PAGE
        });
        let (rt, ids, req_cursor) = (runtime.clone(), chunk.clone(), cursor.clone());
        let page = cx
            .background_executor()
            .spawn(async move {
                rt.list_threads_page_for_host(host_id, ids.as_deref(), req_cursor, limit)
            })
            .await;
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                if host_id.is_remote() && (is_targeted || !append_page) {
                    state
                        .update(cx, |state, cx| state.retry_reading(host_id, chunk, cx))
                        .map_err(closed)?;
                }
                return Err(error.public_message());
            }
        };
        let next_cursor = page.next_cursor.clone();
        total_listed = total_listed.saturating_add(page.threads.len());
        let Some((threads, child_parents)) = apply_listed_page_to_state(
            state,
            host_id,
            epoch,
            chunk.as_deref(),
            append_page,
            page,
            cx,
        )?
        else {
            return Ok(());
        };
        let mut hydrate = PageHydrateCtx {
            host_id,
            epoch,
            child_parents: &child_parents,
            state,
            runtime,
            failed: &mut failed,
            unanswered: &mut unanswered,
        };
        hydrate_members_pages(&mut hydrate, &threads, cx).await?;
        if !is_targeted {
            if next_cursor.is_none() || total_listed >= AUTO_HYDRATE_LIMIT {
                break;
            }
            cursor = next_cursor;
            append_page = true;
        }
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

pub(super) async fn load_more_for_host(
    host_id: HostId,
    cursor: ThreadSummaryCursor,
    state: &WeakEntity<WorkbenchState>,
    runtime: &BackendRuntime,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let epoch = state
        .read_with(cx, |s, _| s.async_refresh.threads.list.host_epoch(host_id))
        .map_err(closed)?;
    let rt = runtime.clone();
    let page = cx
        .background_executor()
        .spawn(async move {
            rt.list_threads_page_for_host(host_id, None, Some(cursor), Some(PAGE_THREADS))
        })
        .await
        .map_err(|e| e.public_message())?;
    let Some((threads, child_parents)) =
        apply_listed_page_to_state(state, host_id, epoch, None, true, page, cx)?
    else {
        return Ok(());
    };
    let mut failed = None;
    let mut unanswered = Vec::new();
    let mut hydrate = PageHydrateCtx {
        host_id,
        epoch,
        child_parents: &child_parents,
        state,
        runtime,
        failed: &mut failed,
        unanswered: &mut unanswered,
    };
    hydrate_members_pages(&mut hydrate, &threads, cx).await?;
    failed.map_or(Ok(()), Err)
}

type ListedPageTargets = (Vec<(String, String)>, HashMap<String, String>);

fn apply_listed_page_to_state(
    state: &WeakEntity<WorkbenchState>,
    host_id: HostId,
    epoch: u64,
    only: Option<&[String]>,
    append_page: bool,
    mut page: ThreadListPageResult,
    cx: &mut AsyncApp,
) -> Result<Option<ListedPageTargets>, String> {
    state
        .update(cx, |state, cx| {
            if state.async_refresh.threads.list.host_epoch(host_id) != epoch {
                return None;
            }
            page.threads.retain(|thread| state.lists_thread(thread));
            let threads: Vec<_> = page
                .threads
                .iter()
                .map(|t| (t.project_id.clone(), t.thread_id.clone()))
                .collect();
            let child_parents = state.thread_list().child_parent_ids();
            state.update_thread_list(cx, |list| {
                if only.is_none() {
                    list.pagination.insert(
                        host_id,
                        HostPaginationState {
                            next_cursor: page.next_cursor,
                            loading_more: false,
                        },
                    );
                }
                list.apply_listed_page(host_id, only, &page.missing_ids, page.threads, append_page)
            });
            Some((threads, child_parents))
        })
        .map_err(|_| "Sage closed".to_owned())
}

struct PageHydrateCtx<'a> {
    host_id: HostId,
    epoch: u64,
    child_parents: &'a HashMap<String, String>,
    state: &'a WeakEntity<WorkbenchState>,
    runtime: &'a BackendRuntime,
    failed: &'a mut Option<String>,
    unanswered: &'a mut Vec<String>,
}

async fn hydrate_members_pages(
    ctx: &mut PageHydrateCtx<'_>,
    threads: &[(String, String)],
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let closed = |_| "Sage closed".to_owned();
    let (host_id, epoch) = (ctx.host_id, ctx.epoch);
    for page in threads.chunks(PAGE_THREADS) {
        let (snap_gen, baseline) = ctx
            .state
            .read_with(cx, |s, _| {
                s.async_refresh.threads.list.read_marks.snapshot()
            })
            .map_err(closed)?;
        let (rt, asked, parents) = (
            ctx.runtime.clone(),
            page.to_vec(),
            ctx.child_parents.clone(),
        );
        let loaded = cx
            .background_executor()
            .spawn(async move { load_page(&rt, host_id, &asked, &parents, baseline) })
            .await;
        let mut loaded = match loaded {
            Ok(page) => page,
            Err(_) if host_id.is_remote() => {
                ctx.unanswered
                    .extend(page.iter().map(|(_, thread_id)| thread_id.clone()));
                continue;
            }
            Err(error) => {
                ctx.failed.get_or_insert(error);
                continue;
            }
        };
        ctx.state
            .update(cx, |state, cx| {
                if state.async_refresh.threads.list.host_epoch(host_id) != epoch {
                    return;
                }
                state.async_refresh.threads.list.read_marks.reconcile_page(
                    host_id,
                    snap_gen,
                    &loaded.members,
                    &mut loaded.unread,
                    loaded.fetched_baseline.take(),
                );
                for thread_id in &loaded.reopened {
                    state.done_chat_ids.remove(thread_id);
                }
                if let HostId::Remote(iid) = host_id {
                    state.update_cached_remote_thread_members(iid, &loaded.members, &loaded.unread);
                }
                state.update_thread_list(cx, |list| {
                    list.apply_members(host_id, loaded.members, &loaded.unread)
                        || !loaded.reopened.is_empty()
                });
            })
            .map_err(closed)?;
    }
    Ok(())
}

fn is_untouched_draft(thread: &ListedThread) -> bool {
    thread.binding_id.is_none() && display_chat_title(&thread.title) == "New chat"
}
