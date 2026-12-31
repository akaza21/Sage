//! Explicit GPU texture, background task, worker, and attachment teardown on tab unload (`#1439`).

use gpui::Context;

use super::{BrowserPane, EngineSurface};

/// Reports whether the browser download manager currently holds an active download
/// (protects hidden tabs from freeze/eviction until downloads settle, `#1439`).
pub fn has_active_browser_downloads_for_tab(_tab_key: &str) -> bool {
    super::downloads::has_active_downloads()
}

impl BrowserPane {
    /// Returns whether this browser pane currently has an active download protecting it from freeze/unload.
    pub fn has_active_downloads(&self) -> bool {
        if self.mode.is_artifact_sandbox() {
            return false;
        }
        let key = self
            .browser_tab_id
            .map_or_else(String::new, |id| format!("browser-tab-{id}"));
        has_active_browser_downloads_for_tab(&key)
    }

    /// Reclaims all GPUI `RenderImage` textures, pending async tasks, worker threads, and
    /// `sage-browser` attachment resources before removing a `BrowserPane` entity on unload (`#1439`).
    pub fn teardown_for_unload(&mut self, cx: &mut Context<Self>) {
        self.pending_wake_capture = false;
        self.resize_task = None;
        self.resize_trailing_pending = false;
        self.hover_flush_task = None;
        self.hover_trailing = None;
        self.history_flush_task = None;
        self.find_task = None;
        self.pin_task = None;
        self.pin_refresh_task = None;
        self.autofill_task = None;
        self.autofill_probe_task = None;
        self.snapshot_decode_task = None;
        self.downloads_watch_task = None;
        self.ntp.refresh_task = None;
        self.ntp.recent_origins_task = None;
        self.worker_task = None;

        if let Some(worker) = self.worker.take() {
            worker.shutdown();
        }
        self.replace_surface(EngineSurface::Idle, cx);
        self.set_last_live_frame(None, cx);
    }
}
