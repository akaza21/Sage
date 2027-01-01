//! Reactive GPUI state for background multi-harness session import and 1-click harness installation.

use std::collections::HashMap;

use gpui::Context;
use sage_host_protocol::event::{WireHarnessInstallProgress, WireSessionImportProgress};
use sage_host_protocol::rpc::WireImportScanSummary;

use super::WorkbenchState;

#[derive(Debug, Clone, Default)]
pub struct SessionImportUiState {
    pub scan: Option<WireImportScanSummary>,
    pub scanning: bool,
    pub scan_error: Option<String>,
    pub progress: Option<WireSessionImportProgress>,
    pub selected_harnesses: Vec<String>,
    pub create_missing_projects: bool,
    pub include_deleted: bool,
    pub panel_open: bool,
    pub harness_installs: HashMap<String, WireHarnessInstallProgress>,
}

impl WorkbenchState {
    pub(super) fn apply_session_import_progress(
        &mut self,
        progress: WireSessionImportProgress,
        cx: &mut Context<Self>,
    ) {
        self.session_import.progress = Some(progress);
        cx.notify();
    }

    pub(super) fn apply_harness_install_progress(
        &mut self,
        progress: WireHarnessInstallProgress,
        cx: &mut Context<Self>,
    ) {
        self.session_import
            .harness_installs
            .insert(progress.harness_id.clone(), progress);
        cx.notify();
    }
}
