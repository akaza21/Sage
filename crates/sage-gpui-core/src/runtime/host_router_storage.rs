//! Storage headroom (`#1425`), archived thread paging (`#1426`), and crash-recoverable
//! cleanup / verified export / orphan reconciliation (`#1431`) facades on `BackendRuntime`.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use sage_acp_store::{ThreadSummaryCursor, ThreadSummaryScope};
use sage_core::error::AppResult;
use sage_domain::chat::ArchivedChatSummary;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse, WireThreadListCursor};
use sage_workbench_store::{
    ArchivedThreadSummaryItem, ArchivedThreadSummaryPage, CleanupOptions, CleanupPreview,
    CleanupScope, ExternalStorageBreakdown, SidecarReconcileReport, StorageHeadroomSnapshot,
    VerifiedCleanupExport,
};

use super::BackendRuntime;

const MAX_REMOTE_ARCHIVED_FILTER_PAGES: usize = 4;

impl BackendRuntime {
    /// Fast read-only Phase 1 SQLite storage headroom and limiting-quota snapshot (`#1425`).
    pub fn load_storage_headroom(&self) -> AppResult<StorageHeadroomSnapshot> {
        sage_workbench_store::load_storage_headroom(self.database())
    }

    pub fn storage_write_generation(&self) -> u64 {
        self.database().write_generation()
    }

    /// Phase 2 cancellable, symlink-safe external storage scan (`#1425`).
    pub fn scan_external_storage(
        &self,
        shared_voice_folder: Option<&Path>,
        cancel: &AtomicBool,
    ) -> AppResult<ExternalStorageBreakdown> {
        sage_workbench_store::scan_external_storage_for_database(
            self.database(),
            shared_voice_folder,
            cancel,
        )
    }

    /// Keyset-paged archived thread summary query (`#1426`).
    pub fn page_archived_threads(
        &self,
        project_id: Option<&str>,
        title_contains: Option<&str>,
        cursor: Option<ThreadSummaryCursor>,
        limit: usize,
    ) -> AppResult<ArchivedThreadSummaryPage> {
        sage_workbench_store::page_archived_threads(
            self.database(),
            self.settings(),
            project_id,
            title_contains,
            cursor,
            limit,
        )
    }

    pub fn count_archived_threads(&self, project_id: Option<&str>) -> AppResult<u64> {
        sage_workbench_store::count_thread_summaries(
            self.database(),
            ThreadSummaryScope::Archived,
            project_id,
        )
    }

    /// Keyset-paged archived thread summaries across both Local and Remote hosts (`#1426`).
    pub fn page_archived_threads_for_host(
        &self,
        host_id: HostId,
        project_id: Option<&str>,
        query: Option<&str>,
        cursor: Option<ThreadSummaryCursor>,
        limit: usize,
    ) -> sage_core::error::AppResult<ArchivedThreadSummaryPage> {
        use sage_core::error::AppError;
        let page_limit = limit.clamp(1, 512);
        match host_id {
            HostId::Local => self
                .page_archived_threads(project_id, query, cursor, page_limit)
                .map_err(|e| AppError::InvalidRequest(e.to_string())),
            HostId::Remote(iid) => {
                let supports = self
                    .remote_host_capabilities(iid)
                    .is_some_and(|c| c.targeted_thread_queries);
                if !supports {
                    return Err(AppError::InvalidRequest(
                        "remote host does not support archived paging".into(),
                    ));
                }
                let needle = query
                    .map(|q| q.trim().to_lowercase())
                    .filter(|q| !q.is_empty());
                let filtering = project_id.is_some() || needle.is_some();
                let max_rounds = if filtering {
                    MAX_REMOTE_ARCHIVED_FILTER_PAGES
                } else {
                    1
                };
                let (mut cur, mut items, mut total_roots, mut rev) =
                    (cursor, Vec::with_capacity(page_limit), 0u64, 0u64);
                for _ in 0..max_rounds {
                    let req = HostRequest::ListThreads {
                        only: None,
                        cursor: cur.take().map(|c| WireThreadListCursor {
                            updated_at: c.sort_at,
                            thread_id: c.chat_id,
                        }),
                        limit: Some(page_limit as u32),
                        archived: Some(true),
                    };
                    let HostResponse::ThreadList(page) = self
                        .call_host_blocking(host_id, req)
                        .map_err(|e| AppError::ComputerDidNotAnswer(e.to_string()))?
                    else {
                        return Err(AppError::InvalidRequest(
                            "unexpected ListThreads archived response".into(),
                        ));
                    };
                    rev = page.event_seq;
                    total_roots = page.total_roots.unwrap_or(page.threads.len() as u64);
                    cur = page.next_cursor.map(|c| ThreadSummaryCursor {
                        sort_at: c.updated_at,
                        chat_id: c.thread_id,
                    });
                    for t in page.threads {
                        if project_id.is_some_and(|pid| t.project_id != pid) {
                            continue;
                        }
                        if let Some(ref q) = needle {
                            let proj = t.project_name.as_deref().unwrap_or("No project");
                            if !proj.to_lowercase().contains(q)
                                && !t.title.to_lowercase().contains(q)
                            {
                                continue;
                            }
                        }
                        items.push(ArchivedThreadSummaryItem {
                            project_id: t.project_id,
                            project_name: t.project_name,
                            summary: ArchivedChatSummary {
                                id: t.thread_id,
                                title: t.title,
                                other_chats: t.other_chats.unwrap_or(0),
                                updated_at: Some(t.updated_at),
                            },
                        });
                    }
                    if items.len() >= page_limit || cur.is_none() {
                        break;
                    }
                }
                if items.len() > page_limit {
                    items.truncate(page_limit);
                    cur = items.last().map(|last| ThreadSummaryCursor {
                        sort_at: last.summary.updated_at.unwrap_or(0),
                        chat_id: last.summary.id.clone(),
                    });
                }
                Ok(ArchivedThreadSummaryPage {
                    total_roots: if filtering {
                        items.len() as u64
                    } else {
                        total_roots
                    },
                    items,
                    next_cursor: cur,
                    store_revision: rev,
                })
            }
        }
    }

    /// Keyset-paged local archived search matching BOTH chat titles and project names (`#1426`).
    pub fn page_local_archived_threads_matching(
        &self,
        matched_project_ids: &[String],
        query: Option<&str>,
        cursor: Option<ThreadSummaryCursor>,
        limit: usize,
    ) -> sage_core::error::AppResult<ArchivedThreadSummaryPage> {
        use sage_core::error::AppError;
        let page_limit = limit.clamp(1, 512);
        let trimmed = query.map(str::trim).filter(|q| !q.is_empty());
        if trimmed.is_none() || matched_project_ids.is_empty() {
            return self
                .page_archived_threads(None, trimmed, cursor, page_limit)
                .map_err(|e| AppError::InvalidRequest(e.to_string()));
        }
        let mut by_id: HashMap<String, ArchivedThreadSummaryItem> = HashMap::new();
        let mut any_more = false;
        let mut rev = 0u64;
        let title_page = self
            .page_archived_threads(None, trimmed, cursor.clone(), page_limit)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        any_more |= title_page.next_cursor.is_some();
        rev = rev.max(title_page.store_revision);
        for item in title_page.items {
            by_id.entry(item.summary.id.clone()).or_insert(item);
        }
        for pid in matched_project_ids {
            let proj_page = self
                .page_archived_threads(Some(pid), None, cursor.clone(), page_limit)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
            any_more |= proj_page.next_cursor.is_some();
            rev = rev.max(proj_page.store_revision);
            for item in proj_page.items {
                by_id.entry(item.summary.id.clone()).or_insert(item);
            }
        }
        let mut items: Vec<ArchivedThreadSummaryItem> = by_id.into_values().collect();
        items.sort_by(|a, b| {
            Reverse(a.summary.updated_at.unwrap_or(0))
                .cmp(&Reverse(b.summary.updated_at.unwrap_or(0)))
                .then_with(|| a.summary.id.cmp(&b.summary.id))
        });
        let truncated = items.len() > page_limit;
        if truncated {
            items.truncate(page_limit);
        }
        let next_cursor = (any_more || truncated)
            .then(|| {
                items.last().map(|last| ThreadSummaryCursor {
                    sort_at: last.summary.updated_at.unwrap_or(0),
                    chat_id: last.summary.id.clone(),
                })
            })
            .flatten();
        let total_roots = items.len() as u64 + u64::from(next_cursor.is_some());
        Ok(ArchivedThreadSummaryPage {
            items,
            next_cursor,
            total_roots,
            store_revision: rev,
        })
    }

    /// Returns the exact archived thread root count on a local or remote host (`#1426`).
    pub(crate) fn count_archived_threads_for_host(&self, host_id: HostId) -> Result<u64, String> {
        match host_id {
            HostId::Local => self.count_archived_threads(None).map_err(|e| e.to_string()),
            HostId::Remote(iid) => {
                let supports = self
                    .remote_host_capabilities(iid)
                    .is_some_and(|c| c.targeted_thread_queries);
                if !supports {
                    return Err("remote host does not support archived count".into());
                }
                let req = HostRequest::ListThreads {
                    only: None,
                    cursor: None,
                    limit: Some(1),
                    archived: Some(true),
                };
                let HostResponse::ThreadList(page) = self
                    .call_host_blocking(host_id, req)
                    .map_err(|e| e.to_string())?
                else {
                    return Err("unexpected ListThreads archived count response".into());
                };
                Ok(page.total_roots.unwrap_or(page.threads.len() as u64))
            }
        }
    }

    /// Sums exact archived root counts across local and connected remote hosts, falling back
    /// to cached rail counts for offline or legacy peers (`#1426`).
    pub fn count_archived_threads_across_hosts(
        &self,
        targets: Vec<(HostId, bool, usize)>,
    ) -> usize {
        targets
            .into_iter()
            .map(|(host_id, connected, fallback)| {
                if connected {
                    self.count_archived_threads_for_host(host_id)
                        .map(|n| n as usize)
                        .unwrap_or(fallback)
                } else {
                    fallback
                }
            })
            .sum()
    }

    /// Read-only reclaimable-storage preview across all matching projects (`#1431`).
    pub fn preview_cleanup_across_projects(
        &self,
        scope: CleanupScope,
    ) -> AppResult<Vec<CleanupPreview>> {
        sage_workbench_store::preview_cleanup_across_projects(self.database(), scope)
    }

    /// SHA-256 read-back verified pre-deletion export across matching projects (`#1431`).
    pub fn export_cleanup_across_projects_verified(
        &self,
        scope: CleanupScope,
        output_dir: &Path,
    ) -> AppResult<Vec<VerifiedCleanupExport>> {
        let projects = sage_workbench_store::stale_projects(self.database(), scope)?;
        let mut exports = Vec::with_capacity(projects.len());
        for project_id in projects {
            exports.push(sage_workbench_store::export_cleanup_scope_verified(
                self.database(),
                &project_id,
                scope,
                output_dir,
            )?);
        }
        Ok(exports)
    }

    /// Crash-recoverable multi-store cleanup across all matching projects (`#1431`).
    pub fn clean_up_with_recovery(
        &self,
        scope: CleanupScope,
        options: CleanupOptions,
    ) -> AppResult<Vec<String>> {
        if let Err(error) = self.reconcile_purged_sidecars() {
            tracing::warn!(%error, "pre-cleanup sidecar reconciliation failed");
        }
        let projects = sage_workbench_store::stale_projects(self.database(), scope)?;
        let mut deleted = Vec::new();
        for project_id in projects {
            let outcome = sage_workbench_store::clean_up_with_recovery(
                self.database(),
                self.settings(),
                &project_id,
                scope,
                options,
            )?;
            deleted.extend(outcome.deleted);
            if let Some(refusal) = outcome.refusal {
                return Err(refusal);
            }
        }
        Ok(deleted)
    }

    /// Replays interrupted sidecar purge intents and removes orphaned artifacts/blobs (`#1431`).
    pub fn reconcile_purged_sidecars(&self) -> AppResult<SidecarReconcileReport> {
        sage_workbench_store::reconcile_purged_sidecars(self.database(), Some(self.settings()))
    }
}
