//! Reactive GPUI state for background multi-harness session import and 1-click harness installation.

use std::collections::HashMap;

use gpui::Context;
use sage_host_protocol::event::{
    WireHarnessInstallProgress, WireHarnessInstallState, WireSessionImportProgress,
    WireSessionImportState,
};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{WireImportHarnessScan, WireImportScanSummary};

use super::{SurfacePage, WorkbenchState};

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
    pub scan_host_id: Option<HostId>,
    pub scan_gen: u64,
}

impl SessionImportUiState {
    pub fn is_running(&self) -> bool {
        self.progress
            .as_ref()
            .is_some_and(|p| p.state == WireSessionImportState::Running)
    }

    pub fn is_harness_selected(&self, harness_id: &str) -> bool {
        self.selected_harnesses.iter().any(|id| id == harness_id)
    }

    pub fn available_count(&self, row: &WireImportHarnessScan) -> u32 {
        if self.include_deleted {
            row.new_count.saturating_add(row.purged_count)
        } else {
            row.new_count
        }
    }

    pub fn selected_importable_count(&self) -> u32 {
        self.scan.as_ref().map_or(0, |scan| {
            scan.harnesses
                .iter()
                .filter(|h| self.is_harness_selected(&h.harness_id))
                .map(|h| self.available_count(h))
                .fold(0_u32, u32::saturating_add)
        })
    }

    pub fn has_purged_sessions(&self) -> bool {
        self.scan
            .as_ref()
            .is_some_and(|s| s.harnesses.iter().any(|h| h.purged_count > 0))
    }

    pub fn is_installing_harness(&self, harness_id: &str) -> bool {
        self.harness_installs
            .get(harness_id)
            .is_some_and(|p| p.state == WireHarnessInstallState::Running)
    }
}

impl WorkbenchState {
    pub fn toggle_import_panel(&mut self, cx: &mut Context<Self>) {
        self.session_import.panel_open = !self.session_import.panel_open;
        if self.session_import.panel_open {
            self.ensure_import_scan_loaded(cx);
        }
        cx.notify();
    }

    pub fn ensure_import_scan_loaded(&mut self, cx: &mut Context<Self>) {
        let stale = self.session_import.scan_host_id != Some(self.active_host_id());
        if (self.session_import.scan.is_none() || stale) && !self.session_import.scanning {
            self.scan_importable_sessions(cx);
        }
    }

    pub fn toggle_import_harness(&mut self, harness_id: &str, cx: &mut Context<Self>) {
        let selected = &mut self.session_import.selected_harnesses;
        if let Some(pos) = selected.iter().position(|id| id == harness_id) {
            selected.remove(pos);
        } else {
            selected.push(harness_id.to_owned());
        }
        cx.notify();
    }

    pub fn set_import_create_missing_projects(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.session_import.create_missing_projects = enabled;
        cx.notify();
    }

    pub fn set_import_include_deleted(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.session_import.include_deleted = enabled;
        if enabled && self.session_import.selected_harnesses.is_empty() {
            self.select_default_import_harnesses();
        }
        cx.notify();
    }

    pub fn scan_importable_sessions(&mut self, cx: &mut Context<Self>) {
        if self.session_import.scanning {
            return;
        }
        let host_id = self.active_host_id();
        self.session_import.scanning = true;
        self.session_import.scan_error = None;
        self.session_import.scan_gen = self.session_import.scan_gen.wrapping_add(1);
        let scan_gen = self.session_import.scan_gen;
        let runtime = self.runtime.clone();
        let need_status = self.session_import.progress.is_none();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let scan = runtime.scan_importable_sessions(host_id, None, None).await;
            let active = if need_status {
                runtime.session_import_status(host_id).await.ok()
            } else {
                None
            };
            let _ = this.update(cx, |s, cx| {
                if s.session_import.scan_gen != scan_gen || s.active_host_id() != host_id {
                    return;
                }
                s.session_import.scanning = false;
                let host_changed = s.session_import.scan_host_id != Some(host_id);
                s.session_import.scan_host_id = Some(host_id);
                match scan {
                    Ok(summary) => {
                        s.session_import.scan = Some(summary);
                        s.session_import.scan_error = None;
                        if host_changed || s.session_import.selected_harnesses.is_empty() {
                            s.select_default_import_harnesses();
                        }
                    }
                    Err(err) => s.session_import.scan_error = Some(err.public_message()),
                }
                if let Some(st) = active.filter(|p| p.state != WireSessionImportState::Idle) {
                    s.session_import.progress = Some(st);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_session_import(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session_import.is_running() {
            return true;
        }
        let harnesses = self.session_import.selected_harnesses.clone();
        if harnesses.is_empty() {
            self.push_toast("Select at least one harness to import.", false);
            return false;
        }
        let host_id = self.active_host_id();
        let create_missing = self.session_import.create_missing_projects;
        let include_deleted = self.session_import.include_deleted;
        self.session_import.progress = Some(WireSessionImportProgress {
            state: WireSessionImportState::Running,
            total_discovered: self.session_import.selected_importable_count(),
            ..Default::default()
        });
        self.push_toast("Importing session history in the background…", false);
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .start_session_import(host_id, harnesses, None, create_missing, include_deleted)
                .await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(status) => s.apply_session_import_progress(status, cx),
                Err(err) => {
                    let msg = err.public_message();
                    s.session_import.progress = Some(WireSessionImportProgress {
                        state: WireSessionImportState::Failed,
                        error: Some(msg.clone()),
                        ..Default::default()
                    });
                    s.push_toast(format!("Could not start session import: {msg}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    pub fn cancel_session_import(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self
            .session_import
            .progress
            .as_ref()
            .filter(|p| p.state == WireSessionImportState::Running && !p.job_id.is_empty())
            .map(|p| p.job_id.clone())
        else {
            return;
        };
        let (host_id, runtime) = (self.active_host_id(), self.runtime.clone());
        cx.spawn(async move |this, cx| {
            if let Ok(status) = runtime.cancel_session_import(host_id, job_id).await {
                let _ = this.update(cx, |s, cx| s.apply_session_import_progress(status, cx));
            }
        })
        .detach();
    }

    pub fn start_curated_harness_install(&mut self, harness_id: String, cx: &mut Context<Self>) {
        if self.session_import.is_installing_harness(&harness_id) {
            return;
        }
        let host_id = self.active_host_id();
        self.session_import.harness_installs.insert(
            harness_id.clone(),
            mk_install(harness_id.clone(), WireHarnessInstallState::Running, None),
        );
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime.install_harness(host_id, harness_id.clone()).await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(status) => s.apply_harness_install_progress(status, cx),
                Err(err) => {
                    let msg = err.public_message();
                    let failed = mk_install(
                        harness_id,
                        WireHarnessInstallState::Failed,
                        Some(msg.clone()),
                    );
                    s.session_import
                        .harness_installs
                        .insert(failed.harness_id.clone(), failed);
                    s.push_toast(msg, true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn cancel_curated_harness_install(&mut self, harness_id: &str, cx: &mut Context<Self>) {
        let Some(install_id) = self
            .session_import
            .harness_installs
            .get(harness_id)
            .filter(|p| p.state == WireHarnessInstallState::Running && !p.install_id.is_empty())
            .map(|p| p.install_id.clone())
        else {
            return;
        };
        let (host_id, runtime) = (self.active_host_id(), self.runtime.clone());
        cx.spawn(async move |_, _| {
            let _ = runtime.cancel_harness_install(host_id, install_id).await;
        })
        .detach();
    }

    pub fn open_imported_done_threads(&mut self, cx: &mut Context<Self>) {
        self.open_surface_page(SurfacePage::Threads, cx);
    }

    fn select_default_import_harnesses(&mut self) {
        self.session_import.selected_harnesses = self
            .session_import
            .scan
            .as_ref()
            .map(|scan| {
                scan.harnesses
                    .iter()
                    .filter(|h| self.session_import.available_count(h) > 0)
                    .map(|h| h.harness_id.clone())
                    .collect()
            })
            .unwrap_or_default();
    }

    fn refresh_done_marks_after_import(&mut self, cx: &mut Context<Self>) {
        if !self.active_host_id().is_local() {
            self.async_refresh.threads.all_changed();
            self.ensure_thread_list(cx);
            self.schedule_rail_refresh(cx);
            return;
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { runtime.settings().done_chat_ids().ok() })
                .await;
            if let Some(done_ids) = done {
                let _ = this.update(cx, |s, cx| {
                    s.done_chat_ids = done_ids;
                    s.async_refresh.threads.all_changed();
                    s.ensure_thread_list(cx);
                    s.schedule_rail_refresh(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn apply_session_import_progress(
        &mut self,
        progress: WireSessionImportProgress,
        cx: &mut Context<Self>,
    ) {
        let prev = self.session_import.progress.as_ref();
        let was_running = prev.is_some_and(|p| p.state == WireSessionImportState::Running);
        let newly_imported = progress.imported > prev.map_or(0, |p| p.imported);
        let (state, imported, error) = (progress.state, progress.imported, progress.error.clone());
        self.session_import.progress = Some(progress);

        let is_terminal = !matches!(
            state,
            WireSessionImportState::Idle | WireSessionImportState::Running
        );
        if newly_imported || (was_running && is_terminal) {
            self.refresh_done_marks_after_import(cx);
        }
        if was_running && is_terminal {
            let (msg, is_error) = import_terminal_toast(state, imported, error);
            self.push_toast(msg, is_error);
        }
        cx.notify();
    }

    pub(super) fn apply_harness_install_progress(
        &mut self,
        progress: WireHarnessInstallProgress,
        cx: &mut Context<Self>,
    ) {
        let prev_state = self
            .session_import
            .harness_installs
            .get(&progress.harness_id)
            .map(|p| p.state);
        let (hid, next, error) = (
            progress.harness_id.clone(),
            progress.state,
            progress.error.clone(),
        );
        self.session_import
            .harness_installs
            .insert(hid.clone(), progress);

        if prev_state != Some(next) {
            let label = self
                .harnesses
                .iter()
                .find(|h| h.id == hid)
                .map_or(hid, |h| h.name.clone());
            match next {
                WireHarnessInstallState::Completed => {
                    self.push_toast(format!("{label} installed. Checking version…"), false);
                    if self.active_host_id().is_local() {
                        self.recheck_harnesses(cx);
                    } else {
                        self.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
                    }
                }
                WireHarnessInstallState::Failed => {
                    let msg = error.unwrap_or_else(|| format!("Could not install {label}."));
                    self.push_toast(msg, true);
                }
                WireHarnessInstallState::Cancelled => {
                    self.push_toast(format!("Cancelled {label} installation."), false);
                }
                WireHarnessInstallState::Running => {}
            }
        }
        cx.notify();
    }
}

fn import_terminal_toast(
    state: WireSessionImportState,
    imported: u32,
    error: Option<String>,
) -> (String, bool) {
    match state {
        WireSessionImportState::Completed if imported == 0 => (
            "All selected sessions are already in Sage.".to_owned(),
            false,
        ),
        WireSessionImportState::Completed => {
            let s = if imported == 1 { "" } else { "s" };
            (format!("Imported {imported} session{s} into Done."), false)
        }
        WireSessionImportState::StoppedAtHeadroom => (
            format!("Paused import at 80% storage headroom after {imported} session(s)."),
            false,
        ),
        WireSessionImportState::Cancelled => ("Session import cancelled.".to_owned(), false),
        _ => (
            error.unwrap_or_else(|| "Session import failed.".to_owned()),
            true,
        ),
    }
}

fn mk_install(
    harness_id: String,
    state: WireHarnessInstallState,
    error: Option<String>,
) -> WireHarnessInstallProgress {
    WireHarnessInstallProgress {
        install_id: String::new(),
        harness_id,
        state,
        output_tail: String::new(),
        error,
    }
}
