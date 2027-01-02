//! Targeted remote thread listing, batched cross-project member lookup, and
//! on-demand bounded thread outcome reads (`#1396`, `#1397`).

use std::collections::HashSet;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{
    ItemProjection, ListedThread, StoreError, ThreadMember, ThreadMembersBatch,
    ThreadSummaryCursor, ThreadSummaryQuery, ThreadSummaryScope, ThreadSummarySort,
    list_threads as store_list_threads, load_thread_members_batch as store_load_members_batch,
    load_thread_outcome as store_load_thread_outcome, page_thread_summaries,
};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::rpc::{
    DEFAULT_LIST_THREADS_LIMIT, HostResponse, HostRpcError, MAX_LIST_THREADS_LIMIT,
    MAX_LIST_THREADS_ONLY, MAX_THREAD_MEMBERS_BATCH_ROOTS, ProjectThreadBatch, WireListedThread,
    WireThreadListCursor, WireThreadListPage, WireThreadMember, WireThreadMembersBatch,
    WireTurnStatus,
};

use crate::git_wire_repository::invalid;
use crate::local_engine::LocalHostEngine;

const MAX_RAW_BATCH_ENTRIES: usize = MAX_THREAD_MEMBERS_BATCH_ROOTS * 4;

fn map_thread_store_error(error: StoreError) -> HostRpcError {
    match error {
        StoreError::Capacity { resource, limit } => HostRpcError::CapacityExceeded {
            message: format!("request exceeds {resource} limit of {limit}"),
        },
        other => invalid(other),
    }
}

fn map_thread_app_error(error: StoreError) -> AppError {
    match error {
        StoreError::Capacity { resource, limit } => {
            AppError::ResourceLimit(format!("request exceeds {resource} limit of {limit}"))
        }
        other => AppError::InvalidRequest(other.to_string()),
    }
}

fn listed_to_wire(thread: ListedThread) -> WireListedThread {
    WireListedThread {
        project_id: thread.project_id,
        project_name: thread.project_name,
        thread_id: thread.thread_id,
        title: thread.title,
        updated_at: thread.updated_at,
        pinned: thread.pinned,
        binding_id: thread.binding_id,
        created_at: thread.created_at,
        parent_chat_id: thread.parent_chat_id,
        other_chats: None,
    }
}

fn member_to_wire(member: ThreadMember) -> WireThreadMember {
    WireThreadMember {
        project_id: member.status.project_id,
        chat_id: member.status.chat_id,
        title: member.status.title.as_str().to_owned(),
        thread_id: member.thread_id,
        parent_chat_id: member.parent_chat_id,
        subagent: member.subagent,
        created_at: member.created_at,
        lifecycle: member.lifecycle,
        wait_reason: member.wait_reason,
        latest_turn: member.status.latest_turn.map(|t| WireTurnStatus {
            state: t.state,
            updated_at: t.updated_at,
            created_at: t.created_at,
            terminal_at: t.terminal_at,
            sign_in: t.sign_in,
            background: t.background,
            interrupted_on_close: t.interrupted_on_close,
            terminal_reason: t.terminal_reason,
        }),
    }
}

impl LocalHostEngine {
    /// Bounded on-demand outcome read for a single expanded/peeked chat (`#1397`).
    /// Decodes at most 1 result item and bounded work items via 2 set-based SQL
    /// queries instead of loading full chat transcripts on collapsed rows.
    pub fn load_thread_outcome(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<(Option<ItemProjection>, Vec<Vec<ItemProjection>>)> {
        let has_live_lanes = self.acp().resource_stats().live_lanes > 0;
        let database = self.database();
        self.load_thread_outcome_with(project_id, chat_id, move |owner| {
            has_live_lanes
                && sage_acp_store::runs_background_work(
                    database,
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                    owner.session_id.as_str(),
                )
                .unwrap_or(false)
        })
    }

    /// Bounded on-demand outcome read with an explicit live-runtime predicate (`#1397`).
    pub fn load_thread_outcome_with(
        &self,
        project_id: &str,
        chat_id: &str,
        runs: impl Fn(&RuntimeOwner) -> bool,
    ) -> AppResult<(Option<ItemProjection>, Vec<Vec<ItemProjection>>)> {
        let pid = SageProjectId::parse(project_id)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        let cid =
            SageChatId::parse(chat_id).map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        store_load_thread_outcome(self.database(), &pid, &cid, runs).map_err(map_thread_app_error)
    }

    /// Cross-project batched thread member loader enforcing the 128-root ceiling (`#1396`).
    pub fn load_thread_members_batch(
        &self,
        project_threads: &[(&str, &str)],
    ) -> AppResult<ThreadMembersBatch> {
        store_load_members_batch(self.database(), project_threads).map_err(map_thread_app_error)
    }

    pub(crate) fn handle_load_thread_members(
        &self,
        project_id: String,
        thread_ids: Vec<String>,
    ) -> Result<HostResponse, HostRpcError> {
        let pid = SageProjectId::parse(project_id).map_err(invalid)?;
        let mut seen = HashSet::with_capacity(thread_ids.len().min(MAX_THREAD_MEMBERS_BATCH_ROOTS));
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        for tid in &thread_ids {
            if pairs.len() >= MAX_THREAD_MEMBERS_BATCH_ROOTS {
                break;
            }
            if seen.insert(tid.as_str()) {
                pairs.push((pid.as_str(), tid.as_str()));
            }
        }
        if pairs.is_empty() {
            return Ok(HostResponse::ThreadMembers(Vec::new()));
        }
        let batch =
            store_load_members_batch(self.database(), &pairs).map_err(map_thread_store_error)?;
        let wire = batch.members.into_iter().map(member_to_wire).collect();
        Ok(HostResponse::ThreadMembers(wire))
    }

    pub(crate) fn handle_list_threads(
        &self,
        only: Option<Vec<String>>,
        cursor: Option<WireThreadListCursor>,
        limit: Option<u32>,
        archived: Option<bool>,
    ) -> Result<HostResponse, HostRpcError> {
        let event_seq = self.event_seq();
        if let Some(requested) = only {
            if requested.len() > MAX_LIST_THREADS_ONLY {
                return Err(HostRpcError::CapacityExceeded {
                    message: format!(
                        "at most {MAX_LIST_THREADS_ONLY} thread IDs may be requested at once"
                    ),
                });
            }
            let mut seen = HashSet::with_capacity(requested.len());
            let mut unique = Vec::with_capacity(requested.len());
            for id in requested {
                if seen.insert(id.clone()) {
                    unique.push(id);
                }
            }
            if unique.is_empty() {
                return Ok(HostResponse::ThreadList(WireThreadListPage {
                    threads: Vec::new(),
                    missing_ids: Vec::new(),
                    next_cursor: None,
                    event_seq,
                    total_roots: None,
                }));
            }
            let listed = store_list_threads(self.database(), Some(&unique))
                .map_err(map_thread_store_error)?;
            let found: HashSet<&str> = listed.iter().map(|t| t.thread_id.as_str()).collect();
            let missing_ids = unique
                .iter()
                .filter(|id| !found.contains(id.as_str()))
                .cloned()
                .collect();
            let threads = listed.into_iter().map(listed_to_wire).collect();
            return Ok(HostResponse::ThreadList(WireThreadListPage {
                threads,
                missing_ids,
                next_cursor: None,
                event_seq,
                total_roots: None,
            }));
        }

        let page_limit = limit
            .unwrap_or(DEFAULT_LIST_THREADS_LIMIT)
            .clamp(1, MAX_LIST_THREADS_LIMIT) as usize;
        let parsed_cursor = cursor.map(|c| ThreadSummaryCursor {
            sort_at: c.updated_at,
            chat_id: c.thread_id,
        });
        if archived == Some(true) {
            let page = sage_workbench_store::page_archived_threads(
                self.database(),
                self.settings(),
                None,
                None,
                parsed_cursor,
                page_limit,
            )
            .map_err(crate::local_engine::map_app_error)?;
            let threads = page
                .items
                .into_iter()
                .map(|item| {
                    let updated_at = item.summary.updated_at.unwrap_or(0);
                    WireListedThread {
                        project_id: item.project_id,
                        project_name: item.project_name,
                        thread_id: item.summary.id,
                        title: item.summary.title,
                        updated_at,
                        pinned: false,
                        binding_id: None,
                        created_at: updated_at,
                        parent_chat_id: None,
                        other_chats: Some(item.summary.other_chats),
                    }
                })
                .collect();
            let next_cursor = page.next_cursor.map(|c| WireThreadListCursor {
                updated_at: c.sort_at,
                thread_id: c.chat_id,
            });
            return Ok(HostResponse::ThreadList(WireThreadListPage {
                threads,
                missing_ids: Vec::new(),
                next_cursor,
                event_seq,
                total_roots: Some(page.total_roots),
            }));
        }
        let page = page_thread_summaries(
            self.database(),
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Active,
                project_id: None,
                title_contains: None,
                sort: ThreadSummarySort::UpdatedAt,
                cursor: parsed_cursor,
                limit: page_limit,
            },
        )
        .map_err(map_thread_store_error)?;
        let threads = page
            .rows
            .iter()
            .map(|row| listed_to_wire(row.to_listed_thread()))
            .collect();
        let next_cursor = page.next_cursor.map(|c| WireThreadListCursor {
            updated_at: c.sort_at,
            thread_id: c.chat_id,
        });
        Ok(HostResponse::ThreadList(WireThreadListPage {
            threads,
            missing_ids: Vec::new(),
            next_cursor,
            event_seq,
            total_roots: None,
        }))
    }

    pub(crate) fn handle_load_thread_members_batch(
        &self,
        projects: Vec<ProjectThreadBatch>,
    ) -> Result<HostResponse, HostRpcError> {
        if projects.is_empty() {
            return Ok(HostResponse::ThreadMembersBatch(WireThreadMembersBatch {
                members: Vec::new(),
                missing_thread_ids: Vec::new(),
            }));
        }
        if projects.len() > MAX_THREAD_MEMBERS_BATCH_ROOTS {
            return Err(HostRpcError::CapacityExceeded {
                message: format!(
                    "at most {MAX_THREAD_MEMBERS_BATCH_ROOTS} project batches may be requested"
                ),
            });
        }
        let mut raw_entries = 0usize;
        let mut parsed_projects = Vec::with_capacity(projects.len());
        for batch in projects {
            raw_entries = raw_entries.saturating_add(batch.thread_ids.len());
            if raw_entries > MAX_RAW_BATCH_ENTRIES {
                return Err(HostRpcError::CapacityExceeded {
                    message: format!(
                        "batch exceeds maximum raw entry bound of {MAX_RAW_BATCH_ENTRIES}"
                    ),
                });
            }
            let pid = SageProjectId::parse(batch.project_id).map_err(invalid)?;
            parsed_projects.push((pid, batch.thread_ids));
        }

        let mut seen = HashSet::new();
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        for (pid, thread_ids) in &parsed_projects {
            for tid in thread_ids {
                if seen.insert((pid.as_str(), tid.as_str())) {
                    if pairs.len() >= MAX_THREAD_MEMBERS_BATCH_ROOTS {
                        return Err(HostRpcError::CapacityExceeded {
                            message: format!(
                                "at most {MAX_THREAD_MEMBERS_BATCH_ROOTS} unique root threads may be loaded per batch"
                            ),
                        });
                    }
                    pairs.push((pid.as_str(), tid.as_str()));
                }
            }
        }
        if pairs.is_empty() {
            return Ok(HostResponse::ThreadMembersBatch(WireThreadMembersBatch {
                members: Vec::new(),
                missing_thread_ids: Vec::new(),
            }));
        }

        let batch =
            store_load_members_batch(self.database(), &pairs).map_err(map_thread_store_error)?;
        Ok(HostResponse::ThreadMembersBatch(WireThreadMembersBatch {
            members: batch.members.into_iter().map(member_to_wire).collect(),
            missing_thread_ids: batch.missing_thread_ids,
        }))
    }
}
