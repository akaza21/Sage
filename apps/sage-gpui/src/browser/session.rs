//! Browser session worker lifecycle, warm-start standby management, and frame application.

use gpui::Context;

use super::viewport_hygiene::compute_browser_viewport;
use super::worker::{
    SessionWorker, StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch,
};
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame};
use crate::runtime::exact_autofill_origin;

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

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(worker) = &self.worker
            && !self.standby
        {
            worker.submit_command(self.nav_seq, WorkerCommand::SetScreencast(visible));
        }
        cx.notify();
    }

    pub(crate) fn set_frozen(&mut self, frozen: bool, cx: &mut Context<Self>) {
        if self.frozen == frozen {
            return;
        }
        self.frozen = frozen;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetFrozen(frozen));
            if !frozen && self.visible && !self.standby {
                worker.submit_command(self.nav_seq, WorkerCommand::SetScreencast(true));
                worker.submit_command(self.nav_seq, WorkerCommand::CaptureFrame);
            }
        }
        cx.notify();
    }

    pub(crate) fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.muted == muted {
            return;
        }
        self.muted = muted;
        if muted {
            self.audible = false;
        }
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetMuted(muted));
        }
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub fn tab_title(&self) -> Option<&str> {
        match &self.surface {
            EngineSurface::Live(frame) => {
                let title = frame.title.trim();
                (!title.is_empty()).then_some(title)
            }
            _ => None,
        }
    }

    pub fn can_autofill(&self) -> bool {
        !self.mode.is_artifact_sandbox()
            && self.is_live()
            && self
                .current_url
                .as_deref()
                .and_then(exact_autofill_origin)
                .is_some()
    }

    pub(super) fn toast(&self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        let msg = message.into();
        self.state.update(cx, |s, cx| {
            s.push_toast(msg, is_error);
            cx.notify();
        });
    }

    pub(super) fn replace_surface(&mut self, next: EngineSurface, cx: &mut Context<Self>) {
        if let EngineSurface::Live(old) = std::mem::replace(&mut self.surface, next)
            && !self
                .last_live_frame
                .as_ref()
                .is_some_and(|f| std::sync::Arc::ptr_eq(&f.image, &old.image))
        {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
    }

    fn set_last_live_frame(&mut self, next: Option<LiveFrame>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.last_live_frame, next)
            && !matches!(
                &self.surface,
                EngineSurface::Live(cur) if std::sync::Arc::ptr_eq(&cur.image, &old.image)
            )
        {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
    }

    pub(super) fn measured_container_px(&self) -> Option<(f32, f32)> {
        self.frame_bounds
            .get()
            .or_else(|| self.surface_bounds.get())
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    pub(super) fn effective_viewport(&self) -> (u32, u32, f64, bool) {
        let (w, h, scale) = compute_browser_viewport(
            self.viewport == DeviceViewport::Desktop,
            self.viewport.dimensions(self.rotated),
            self.measured_container_px(),
            self.zoom_pct,
        );
        (w, h, scale, self.viewport.is_mobile())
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
        self.worker_seq = self.worker_seq.wrapping_add(1);
        let worker_id = self.worker_seq;
        self.last_dark_mode = self.state.read(cx).palette().is_dark;
        self.last_synced_desktop_vp =
            (self.viewport == DeviceViewport::Desktop).then_some((viewport.0, viewport.1));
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
        };
        let (worker, rx) = match SessionWorker::spawn(launch) {
            Ok(pair) => pair,
            Err(err) => {
                self.standby = false;
                self.notify_tab_unloaded(cx);
                if !is_standby {
                    self.replace_surface(EngineSurface::Idle, cx);
                    self.toast(err, true, cx);
                }
                return;
            }
        };
        self.worker = Some(worker);
        self.worker_task = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = rx.recv().await {
                let keep = this
                    .update(cx, |this, cx| this.apply_worker_batch(worker_id, batch, cx))
                    .is_ok();
                if !keep {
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
            self.toast(super::profile::PROFILE_LOCK_FALLBACK_TOAST, false, cx);
        }
        if let Some(audible) = batch.audible {
            let eff = audible && !self.muted;
            if self.audible != eff {
                self.audible = eff;
                self.sync_tab_meta(cx);
            }
        }
        if let Some((seq, msg, transport_dead, is_navigation)) = batch.error {
            if transport_dead {
                self.teardown_session(cx);
                self.toast(msg, true, cx);
                cx.notify();
                return;
            }
            if self.nav_seq == seq {
                if is_navigation
                    && (self.nav.loading || matches!(self.surface, EngineSurface::Loading { .. }))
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
                self.toast(msg, true, cx);
            }
        }
        if let Some((seq, state, engine_note)) = batch.fallback
            && self.nav_seq == seq
        {
            let nav_id = self.nav.navigation_id.unwrap_or(seq);
            self.pending_preview_focus = false;
            self.settle_nav_aborted(nav_id, false, cx);
            self.replace_surface(EngineSurface::Fallback { state, engine_note }, cx);
            self.sync_tab_meta(cx);
        }
        if let Some((seq, frame)) = batch.frame {
            if self.nav_seq == seq {
                self.apply_live_frame(frame, cx);
            } else if seq == 0 && matches!(self.surface, EngineSurface::Live(_)) {
                self.replace_surface(EngineSurface::Live(frame), cx);
            }
        }
        if let Some((seq, count)) = batch.find
            && self.find_seq == seq
            && self.find_open
        {
            self.find_matches = Some(count);
        }
        if let Some((seq, chat_key, outcome)) = batch.inspect
            && self.nav_seq == seq
        {
            match outcome {
                Ok(el) => self.push_inspected_context(chat_key, el, cx),
                Err(err) => self.toast(err, true, cx),
            }
        }
        if !batch.new_tab_urls.is_empty() {
            let opener_pid = self.browser_tab_id.and_then(|tid| {
                self.state
                    .read(cx)
                    .browser_tab_meta(tid)
                    .and_then(|m| m.project_id.clone())
            });
            for url in batch.new_tab_urls {
                self.state.update(cx, |s, cx| {
                    s.open_new_browser_tab_in_project(opener_pid.clone(), Some(url), cx)
                });
            }
        }
        if batch.closed {
            self.handle_worker_closed(worker_id, cx);
        }
        cx.notify();
    }

    fn notify_tab_unloaded(&self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.browser_tab_id {
            self.state
                .update(cx, |s, cx| s.mark_browser_tab_unloaded(tab_id, cx));
        }
    }

    fn tab_key(&self) -> String {
        self.browser_tab_id
            .map_or_else(|| "browser-0".to_owned(), |id| format!("browser-{id}"))
    }

    pub(super) fn settle_nav_aborted(&mut self, nav_id: u64, canceled: bool, cx: &Context<Self>) {
        let history = self.state.read(cx).runtime.browsing_history();
        let web_error = if canceled {
            sage_browser::WEB_ERROR_OPERATION_CANCELED
        } else {
            sage_browser::WEB_ERROR_UNKNOWN
        };
        let comp = sage_browser::NavigationCompletion {
            success: false,
            web_error,
            source: None,
        };
        let _ = self.nav.settle(&self.tab_key(), nav_id, comp, &history);
        self.nav.loading = false;
    }

    fn reset_worker_runtime_state(&mut self, cx: &mut Context<Self>) {
        self.worker_task = None;
        self.standby = false;
        self.can_go_back = false;
        self.can_go_forward = false;
        self.audible = false;
        self.pending_preview_focus = false;
        self.nav.loading = false;
        self.set_last_live_frame(None, cx);
    }

    pub(super) fn teardown_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.bump_nav_seq();
        self.find_seq = self.find_seq.wrapping_add(1);
        self.resize_task = None;
        self.find_task = None;
        self.last_synced_desktop_vp = None;
        self.find_matches = None;
        self.last_inspected = None;
        self.annotate_active = false;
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
            EngineSurface::Live(_) | EngineSurface::Loading { .. }
        ) {
            self.replace_surface(EngineSurface::Idle, cx);
        }
        self.sync_tab_meta(cx);
        self.notify_tab_unloaded(cx);
        cx.notify();
    }

    fn apply_live_frame(&mut self, frame: LiveFrame, cx: &mut Context<Self>) {
        if !frame.url.is_empty() && frame.url != "about:blank" {
            self.current_url = Some(frame.url.clone());
            if !self.url_focused {
                let show_full = self.state.read(cx).browser_prefs.show_full_url;
                self.pending_url_sync =
                    Some(super::omnibox::format_display_url(&frame.url, show_full));
            }
            if !self.mode.is_artifact_sandbox()
                && let Some(clean_url) = super::omnibox_rules::sanitize_history_url(&frame.url)
            {
                let tab_key = self.tab_key();
                let history = self.state.read(cx).runtime.browsing_history();
                if self.nav.loading {
                    let id = self.nav.navigation_id.unwrap_or(self.nav_seq);
                    self.nav.finish(&tab_key, id, Some(&clean_url), &history);
                } else if self.nav.committed_url.is_none() {
                    let id = self.nav.navigation_id.map_or(1, |n| n.saturating_add(1));
                    self.nav.start(id, &clean_url);
                    self.nav.finish(&tab_key, id, Some(&clean_url), &history);
                } else if self.nav.committed_url.as_deref() != Some(clean_url.as_str()) {
                    self.nav.source_changed(&tab_key, &clean_url, &history);
                }
                if !frame.title.trim().is_empty() {
                    self.nav
                        .set_document_title(&tab_key, &clean_url, &frame.title, &history);
                }
            }
        }
        // W8 (P2-6): Chromium's native navigation history is the sole live Back/Forward source.
        (self.can_go_back, self.can_go_forward, self.nav.loading) =
            (frame.can_go_back, frame.can_go_forward, false);
        self.set_last_live_frame(Some(frame.clone()), cx);
        self.replace_surface(EngineSurface::Live(frame), cx);
        self.sync_tab_meta(cx);
        if self.find_open {
            self.run_find_in_page(cx);
        }
    }

    pub(super) fn sync_tab_meta(&self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_tab_id else {
            return;
        };
        let patch = crate::state::BrowserTabMetaPatch {
            url: self.current_url.clone(),
            title: self.tab_title().map(str::to_owned),
            audible: Some(self.audible),
            muted: Some(self.muted),
            loading: Some(self.nav.loading),
            lifecycle_state: None,
        };
        self.state
            .update(cx, |s, cx| s.apply_browser_tab_patch(tab_id, patch, cx));
    }
}
