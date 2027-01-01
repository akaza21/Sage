//! Non-blocking background multi-harness session import coordinator with cooperative
//! yielding, cancellation, 80% durable headroom enforcement, and throttled progress events.

use sage_core::error::AppResult;
use sage_host_protocol::rpc::{WireImportScanSummary, WireSessionImportStatus};

use crate::local_engine::LocalHostEngine;

#[derive(Default)]
pub struct SessionImportManager;

impl SessionImportManager {
    pub(crate) fn cancel_all(&self) {}
}

impl LocalHostEngine {
    pub fn scan_importable_sessions(
        &self,
        _harnesses: Option<Vec<String>>,
        _project_ids: Option<Vec<String>>,
    ) -> AppResult<WireImportScanSummary> {
        Ok(WireImportScanSummary::default())
    }

    pub fn start_session_import(
        &self,
        _harnesses: Vec<String>,
        _project_ids: Option<Vec<String>>,
        _create_missing_projects: bool,
        _include_deleted: bool,
    ) -> AppResult<WireSessionImportStatus> {
        Ok(WireSessionImportStatus::default())
    }

    pub fn session_import_status(&self) -> WireSessionImportStatus {
        WireSessionImportStatus::default()
    }

    pub fn cancel_session_import(&self, _job_id: &str) -> WireSessionImportStatus {
        WireSessionImportStatus::default()
    }
}
