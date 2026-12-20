//! Browser session worker lifecycle, warm-start standby management, and frame application.

use gpui::Context;

use super::viewport_hygiene::compute_physical_browser_viewport;
use super::worker::{
    SessionWorker, StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch,
};
use super::{BrowserPane, DeviceViewport, EngineSurface};
use crate::ui::toast;

impl BrowserPane {
    pub(crate) fn is_live(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn is_idle(&self) -> bool {
        self.worker.is_none() && matches!(self.surface, EngineSurface::Idle)
    }
    pub fn is_artifact_sandbox(&self) -> bool {
        self.mode.is_artifact_sandbox()
    }
    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }
    /// `Page.captureScreenshot` RPCs issued by this pane's engine sessions (`W57-P2-2`).
    pub fn screenshot_capture_count(&self) -> u64 {
        self.capture_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn can_autofill(&self) -> bool {
        !self.mode.is_artifact_sandbox()
            && self.is_live()
            && self.current_autofill_origin().is_some()
    }

    pub(super) fn measured_container_px(&self) -> Option<(f32, f32)> {
        self.frame_bounds
            .get()
            .or_else(|| self.surface_bounds.get())
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    pub(super) fn effective_viewport(&self) -> ViewportSpec {
        let vp = compute_physical_browser_viewport(
            self.viewport == DeviceViewport::Desktop,
            self.viewport.dimensions(self.rotated),
            self.measured_container_px(),
            self.zoom_pct,
            self.display_scale,
        );
        ViewportSpec {
            css_width: vp.css_width,
            css_height: vp.css_height,
            device_scale: vp.device_scale,
            display_scale: vp.display_scale,
            zoom: vp.zoom,
            mobile: self.viewport.is_mobile(),
        }
    }

    pub fn synced_desktop_viewport(&self) -> Option<(u32, u32)> {
        self.last_synced_desktop_vp
    }

    pub(super) fn live_frame_layout(
        &self,
        frame: &super::LiveFrame,
        fallback_bg: gpui::Hsla,
    ) -> (f32, f32, bool, gpui::Hsla) {
        let (base_w, base_h) = (frame.draw_width.max(1.0), frame.draw_height.max(1.0));
        if self.viewport != DeviceViewport::Desktop {
            return (base_w, base_h, false, fallback_bg);
        }
        let target = self.effective_viewport();
        let frame_stale = super::viewport_hygiene::desktop_viewport_needs_sync(
            Some((frame.viewport_width, frame.viewport_height)),
            (target.css_width, target.css_height),
        );
        let fill = frame_stale || self.resize_trailing_pending;
        let (draw_w, draw_h) = if fill && let Some((cw, ch)) = self.measured_container_px() {
            (base_w.max(cw), base_h.max(ch))
        } else {
            (base_w, base_h)
        };
        let bg = frame.edge_bg.map(gpui::Hsla::from).unwrap_or(fallback_bg);
        (draw_w, draw_h, fill, bg)
    }

    pub(super) fn bump_nav_seq(&mut self) -> u64 {
        self.nav_seq = self.nav_seq.wrapping_add(1);
        self.nav_seq
    }

    /// Opt-in warm-start hook: launches headless Chromium lazily on explicit user intent
    /// (focusing the URL bar or typing on NTP). All subsequent sleep/unload transitions are
    /// owned solely by `BrowserTabLifecycle` (`W7`/`P2-5`).
    pub fn warm_start(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox()
            || !self.visible
            || self.worker.is_some()
            || !matches!(self.surface, EngineSurface::Idle)
        {
            return;
        }
        let seq = self.nav_seq;
        let viewport = self.effective_viewport();
        self.start_worker(seq, StartMode::WarmStandby, viewport, cx);
    }

    pub(crate) fn attach_adopted_popup(
        &mut self,
        handle: super::target_handle::AdoptedPopupHandle,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.bump_nav_seq();
        if let Some(url) = handle.initial_url() {
            let show_full = self.state.read(cx).browser_prefs.show_full_url;
            self.set_url_input_value(
                super::omnibox::format_display_url(&url, show_full),
                window,
                cx,
            );
            self.current_url = Some(url);
        }
        self.nav.loading = true;
        self.replace_surface(EngineSurface::BlankPage, cx);
        let viewport = self.effective_viewport();
        self.start_worker(seq, StartMode::AdoptPopup(handle), viewport, cx);
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub(super) fn start_worker(
        &mut self,
        seq: u64,
        mode: StartMode,
        viewport: ViewportSpec,
        cx: &mut Context<Self>,
    ) {
        let is_standby = matches!(mode, StartMode::WarmStandby);
        self.standby = is_standby;
        if let Some(old) = self.worker.take() {
            old.shutdown();
        }
        self.worker_task = None;
        self.resize_task = None;
        self.resize_trailing_pending = false;
        self.worker_seq = self.worker_seq.wrapping_add(1);
        let worker_id = self.worker_seq;
        self.last_dark_mode = self.state.read(cx).palette().is_dark;
        self.last_synced_desktop_vp = (self.viewport == DeviceViewport::Desktop)
            .then_some((viewport.css_width, viewport.css_height));
        self.last_synced_display_scale = viewport.display_scale;
        let persistent_profile_dir = (!self.mode.is_artifact_sandbox())
            .then(|| self.state.read(cx).runtime.browser_profile_dir());
        let launch = WorkerLaunch {
            id: worker_id,
            seq,
            mode,
            viewport,
            dark_mode: self.last_dark_mode,
            visible: self.visible && !is_standby,
            sandbox: self.mode.sandbox_config().cloned(),
            persistent_profile_dir,
            svg: cx.svg_renderer(),
            capture_count: std::sync::Arc::clone(&self.capture_count),
        };
        let (worker, rx) = match SessionWorker::spawn(launch) {
            Ok(pair) => pair,
            Err(err) => {
                self.standby = false;
                self.notify_tab_unloaded(cx);
                if !is_standby {
                    self.replace_surface(EngineSurface::Idle, cx);
                    toast(&self.state, err, true, cx);
                }
                return;
            }
        };
        if self.console.open && !is_standby {
            worker.submit_command(seq, WorkerCommand::SetConsoleSubscribed(true));
        }
        self.worker = Some(worker);
        self.worker_task = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = rx.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_worker_batch(worker_id, batch, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.handle_worker_closed(worker_id, cx));
        }));
    }

    fn apply_worker_batch(&mut self, worker_id: u64, batch: WorkerBatch, cx: &mut Context<Self>) {
        if self.worker.as_ref().map(SessionWorker::id) != Some(worker_id) {
            return;
        }
        if batch.ephemeral_profile_warning {
            toast(
                &self.state,
                super::profile::PROFILE_LOCK_FALLBACK_TOAST,
                false,
                cx,
            );
        }
        if let Some(audible) = batch.audible {
            let eff = audible && !self.muted;
            if self.audible != eff {
                self.audible = eff;
                self.sync_tab_meta(cx);
            }
        }
        if let Some((seq, msg, transport_dead, is_navigation)) = batch.error {
            let safe_msg = super::preview_fallback::sanitize_browser_toast_error(&msg);
            if transport_dead {
                self.teardown_session(cx);
                toast(&self.state, safe_msg, true, cx);
                cx.notify();
                return;
            }
            if self.nav_seq == seq {
                if is_navigation
                    && (self.nav.loading || matches!(self.surface, EngineSurface::BlankPage))
                {
                    let nav_id = self.nav.navigation_id.unwrap_or(seq);
                    self.pending_preview_focus = false;
                    self.settle_nav_aborted(nav_id, false, cx);
                    let next = self
                        .last_live_frame
                        .clone()
                        .map_or(EngineSurface::Idle, EngineSurface::Live);
                    self.replace_surface(next, cx);
                    self.sync_tab_meta(cx);
                }
                toast(&self.state, safe_msg, true, cx);
            }
        }
        if let Some(seq) = batch.download_nav
            && self.nav_seq == seq
        {
            self.apply_download_nav_cancelled(seq, cx);
        }
        if let Some((seq, err)) = batch.nav_error
            && self.nav_seq == seq
        {
            let nav_id = self.nav.navigation_id.unwrap_or(seq);
            self.pending_preview_focus = false;
            self.settle_nav_aborted(nav_id, false, cx);
            self.replace_surface(EngineSurface::Error(err), cx);
            self.sync_tab_meta(cx);
        }
        if let Some((seq, frame)) = batch.frame {
            if self.nav_seq == seq {
                self.apply_live_frame(frame, cx);
            } else if seq == 0 && matches!(self.surface, EngineSurface::Live(_)) {
                // W54-P2-1: title-only changes travel through `batch.nav_meta` in place; never
                // run `apply_live_frame` (history writes + Find re-runs) on title ticks.
                let meta_changed = self.current_url.as_deref() != Some(frame.url.as_str())
                    || self
                        .last_live_frame
                        .as_ref()
                        .is_some_and(|p| p.nav_gen != frame.nav_gen);
                if meta_changed {
                    self.apply_live_frame(frame, cx);
                } else {
                    let title_changed = self
                        .last_live_frame
                        .as_ref()
                        .is_some_and(|p| p.title != frame.title);
                    self.set_last_live_frame(Some(frame.clone()), cx);
                    self.replace_surface(EngineSurface::Live(frame), cx);
                    if title_changed {
                        self.sync_tab_meta(cx);
                    }
                }
            }
        }
        if let Some(loading) = batch.main_frame_loading
            && self.nav.loading != loading
        {
            self.nav.loading = loading;
            self.sync_tab_meta(cx);
        }
        if let Some(meta) = batch.nav_meta {
            self.apply_nav_meta(meta, cx);
        }
        if let Some((origin, png)) = batch.favicon {
            self.apply_captured_favicon(&origin, &png, cx);
        }
        if let Some((seq, res)) = batch.find
            && self.find_seq == seq
            && self.find_open
        {
            self.find_matches = Some(res);
            self.find_in_flight = false;
            let pending = std::mem::take(&mut self.find_pending_step);
            if pending != 0 {
                self.step_find_in_page(pending, cx);
            }
        }
        if let Some(hover) = batch.comment_hover {
            self.annotation.hover_css_rect = hover;
        }
        if let Some((seq, outcome)) = batch.comment_pick
            && self.nav_seq == seq
        {
            self.on_comment_pick_ready(outcome, cx);
        }
        if batch.downloads_rev.is_some() {
            cx.notify();
        }
        if !batch.console_events.is_empty() {
            for (level, text) in batch.console_events {
                self.console.push_event(&level, &text);
            }
        }
        if let Some(menu) = batch.nav_history {
            self.nav_history_menu = Some(menu);
        }
        if let Some((local_pos, hit)) = batch.page_context_hit {
            self.page_context_seq = self.page_context_seq.wrapping_add(1);
            self.page_context_menu = Some(super::context_menu::PageContextMenuState {
                local_pos,
                hit,
                seq: self.page_context_seq,
                ..Default::default()
            });
        }
        if let Some((intent, text)) = batch.sandbox_selection {
            self.apply_sandbox_selection(intent, text, cx);
        }
        if !batch.adopted_popups.is_empty() || !batch.new_tab_urls.is_empty() {
            self.apply_popup_and_new_tabs(batch.adopted_popups, batch.new_tab_urls, cx);
        }
        if batch.page_closed_tab
            && let Some(tab_id) = self.browser_tab_id
        {
            self.teardown_session(cx);
            self.state.update(cx, |s, cx| {
                s.close_right_pane_tab(crate::state::RightPaneLens::Browser(tab_id), cx);
            });
            return;
        }
        if batch.closed {
            self.handle_worker_closed(worker_id, cx);
        }
        cx.notify();
    }

    fn reset_worker_runtime_state(&mut self, cx: &mut Context<Self>) {
        self.worker_task = None;
        (self.standby, self.can_go_back, self.can_go_forward) = (false, false, false);
        (self.audible, self.pending_preview_focus, self.nav.loading) = (false, false, false);
        self.set_last_live_frame(None, cx);
    }

    pub(super) fn teardown_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_pending_history_title(cx);
        self.bump_nav_seq();
        self.find_seq = self.find_seq.wrapping_add(1);
        self.resize_task = None;
        self.resize_trailing_pending = false;
        self.history_flush_task = None;
        self.find_task = None;
        self.last_synced_desktop_vp = None;
        self.find_matches = None;
        self.exit_comment_mode(cx);
        self.reset_worker_runtime_state(cx);
        self.replace_surface(EngineSurface::Idle, cx);
        let had = self.worker.take().inspect(|w| w.shutdown()).is_some();
        self.sync_tab_meta(cx);
        self.notify_tab_unloaded(cx);
        had
    }

    fn handle_worker_closed(&mut self, worker_id: u64, cx: &mut Context<Self>) {
        if self.worker.as_ref().map(SessionWorker::id) != Some(worker_id) {
            return;
        }
        self.worker = None;
        self.reset_worker_runtime_state(cx);
        if matches!(
            self.surface,
            EngineSurface::Live(_) | EngineSurface::BlankPage
        ) {
            self.replace_surface(EngineSurface::Idle, cx);
        }
        self.sync_tab_meta(cx);
        self.notify_tab_unloaded(cx);
        cx.notify();
    }
}
