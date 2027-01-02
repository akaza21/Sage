//! Targeted remote thread listing and batched cross-project member loading (`#1396`).

use std::collections::{BTreeMap, HashSet};

use sage_acp_store::{
    ThreadMembersBatch, ThreadSummaryCursor, ThreadSummaryQuery, ThreadSummaryScope,
    ThreadSummarySort, list_threads, page_thread_summaries,
};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, ProjectThreadBatch, WireThreadListCursor,
};

use super::BackendRuntime;
use super::host_router_threads::ThreadListPageResult;
use super::host_router_threads::wire::{from_wire_listed_thread, from_wire_member};

fn group_project_batches(project_threads: &[(String, String)]) -> Vec<ProjectThreadBatch> {
    let mut grouped: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (pid, tid) in project_threads {
        let entry = grouped.entry(pid.as_str()).or_default();
        if !entry.iter().any(|existing| existing == tid) {
            entry.push(tid.clone());
        }
    }
    grouped
        .into_iter()
        .map(|(pid, thread_ids)| ProjectThreadBatch {
            project_id: pid.to_owned(),
            thread_ids,
        })
        .collect()
}

impl BackendRuntime {
    /// Targeted or paged thread listing using `HostRequest::ListThreads` when supported (`#1396`),
    /// with automatic legacy `Bootstrap` fallback for older peers.
    pub fn list_threads_page_for_host(
        &self,
        host_id: HostId,
        only: Option<&[String]>,
        cursor: Option<ThreadSummaryCursor>,
        limit: Option<usize>,
    ) -> sage_core::error::AppResult<ThreadListPageResult> {
        use sage_core::error::AppError;
        match host_id {
            HostId::Local => {
                let event_seq = self.inner.engine.event_seq();
                if let Some(requested) = only {
                    let threads = list_threads(self.database(), Some(requested))
                        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                    let found: HashSet<&str> =
                        threads.iter().map(|t| t.thread_id.as_str()).collect();
                    let missing_ids = requested
                        .iter()
                        .filter(|id| !found.contains(id.as_str()))
                        .cloned()
                        .collect();
                    return Ok(ThreadListPageResult {
                        threads,
                        missing_ids,
                        next_cursor: None,
                        event_seq,
                    });
                }
                let page = page_thread_summaries(
                    self.database(),
                    &ThreadSummaryQuery {
                        scope: ThreadSummaryScope::Active,
                        project_id: None,
                        title_contains: None,
                        sort: ThreadSummarySort::UpdatedAt,
                        cursor,
                        limit: limit.unwrap_or(128).clamp(1, 512),
                    },
                )
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                Ok(ThreadListPageResult {
                    threads: page.rows.iter().map(|r| r.to_listed_thread()).collect(),
                    missing_ids: Vec::new(),
                    next_cursor: page.next_cursor,
                    event_seq,
                })
            }
            HostId::Remote(iid) => {
                let supports_targeted = self
                    .remote_host_capabilities(iid)
                    .is_some_and(|c| c.targeted_thread_queries);
                if supports_targeted {
                    let req = HostRequest::ListThreads {
                        only: only.map(<[String]>::to_vec),
                        cursor: cursor.map(|c| WireThreadListCursor {
                            updated_at: c.sort_at,
                            thread_id: c.chat_id,
                        }),
                        limit: limit.map(|l| l.min(u32::MAX as usize) as u32),
                        archived: None,
                    };
                    let resp = self
                        .call_host_blocking(host_id, req)
                        .map_err(|e| AppError::ComputerDidNotAnswer(e.to_string()))?;
                    let HostResponse::ThreadList(page) = resp else {
                        return Err(AppError::InvalidRequest(
                            "unexpected ListThreads response".into(),
                        ));
                    };
                    return Ok(ThreadListPageResult {
                        threads: page
                            .threads
                            .into_iter()
                            .map(from_wire_listed_thread)
                            .collect(),
                        missing_ids: page.missing_ids,
                        next_cursor: page.next_cursor.map(|c| ThreadSummaryCursor {
                            sort_at: c.updated_at,
                            chat_id: c.thread_id,
                        }),
                        event_seq: page.event_seq,
                    });
                }
                let all = self.list_threads_for_host(host_id, only)?;
                let missing_ids = if let Some(requested) = only {
                    let found: HashSet<&str> = all.iter().map(|t| t.thread_id.as_str()).collect();
                    requested
                        .iter()
                        .filter(|id| !found.contains(id.as_str()))
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                Ok(ThreadListPageResult {
                    threads: all,
                    missing_ids,
                    next_cursor: None,
                    event_seq: 0,
                })
            }
        }
    }

    /// 1-RPC cross-project batched thread member loader with legacy per-project fallback (`#1396`).
    pub fn load_thread_members_batch_for_host(
        &self,
        host_id: HostId,
        project_threads: &[(String, String)],
    ) -> sage_core::error::AppResult<ThreadMembersBatch> {
        use sage_core::error::AppError;
        if project_threads.is_empty() {
            return Ok(ThreadMembersBatch {
                members: Vec::new(),
                missing_thread_ids: Vec::new(),
            });
        }
        match host_id {
            HostId::Local => {
                let pairs: Vec<(&str, &str)> = project_threads
                    .iter()
                    .map(|(p, t)| (p.as_str(), t.as_str()))
                    .collect();
                self.inner
                    .engine
                    .load_thread_members_batch(&pairs)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            HostId::Remote(_) => self
                .tokio_handle()
                .block_on(self.load_thread_members_batch_on_host(host_id, project_threads.to_vec()))
                .map_err(AppError::ComputerDidNotAnswer),
        }
    }

    pub(crate) async fn load_thread_members_batch_on_host(
        &self,
        host_id: HostId,
        project_threads: Vec<(String, String)>,
    ) -> Result<ThreadMembersBatch, String> {
        if project_threads.is_empty() {
            return Ok(ThreadMembersBatch {
                members: Vec::new(),
                missing_thread_ids: Vec::new(),
            });
        }
        match host_id {
            HostId::Local => {
                let rt = self.clone();
                self.tokio_handle()
                    .spawn_blocking(move || {
                        rt.load_thread_members_batch_for_host(HostId::Local, &project_threads)
                            .map_err(|e| e.public_message())
                    })
                    .await
                    .map_err(|e| e.to_string())?
            }
            HostId::Remote(iid) => {
                let projects = group_project_batches(&project_threads);
                let supports_batch = self
                    .remote_host_capabilities(iid)
                    .is_some_and(|c| c.targeted_thread_queries);
                if supports_batch {
                    let resp = self
                        .call_host(host_id, HostRequest::LoadThreadMembersBatch { projects })
                        .await
                        .map_err(|e| e.to_string())?;
                    return match resp {
                        HostResponse::ThreadMembersBatch(batch) => Ok(ThreadMembersBatch {
                            members: batch.members.into_iter().map(from_wire_member).collect(),
                            missing_thread_ids: batch.missing_thread_ids,
                        }),
                        _ => Err("unexpected LoadThreadMembersBatch response".into()),
                    };
                }
                let mut members = Vec::new();
                for batch in projects {
                    let resp = self
                        .call_host(
                            host_id,
                            HostRequest::LoadThreadMembers {
                                project_id: batch.project_id,
                                thread_ids: batch.thread_ids,
                            },
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    if let HostResponse::ThreadMembers(list) = resp {
                        members.extend(list.into_iter().map(from_wire_member));
                    }
                }
                Ok(ThreadMembersBatch {
                    members,
                    missing_thread_ids: Vec::new(),
                })
            }
        }
    }
}
