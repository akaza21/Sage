//! Storage headroom (`#1425`), archived thread paging (`#1426`), and crash-recoverable
//! cleanup / verified export / orphan reconciliation (`#1431`) facades on `BackendRuntime`.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use sage_acp_store::{ThreadSummaryCursor, ThreadSummaryScope};
use sage_core::error::AppResult;
use sage_workbench_store::{
    ArchivedThreadSummaryPage, CleanupOptions, CleanupPreview, CleanupScope,
    ExternalStorageBreakdown, SidecarReconcileReport, StorageHeadroomSnapshot,
    VerifiedCleanupExport,
};

use super::BackendRuntime;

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
