//! Browser session worker lifecycle, warm-start standby management, and frame application.

use gpui::Context;

use super::viewport_hygiene::compute_browser_viewport;
use super::warm_start::{BROWSER_WARM_IDLE_SLEEP, BROWSER_WARM_START_DELAY};
use super::worker::{
    SessionWorker, StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch,
};
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame};
use crate::runtime::exact_autofill_origin;

impl BrowserPane {
    pub(super) fn is_live(&self) -> bool {
        self.worker.is_some()
    }

    pub fn is_artifact_sandbox(&self) -> bool {
        self.mode.is_artifact_sandbox()
    }

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(worker) = &self.worker {
            if !self.warm_lifecycle.is_standby() {
                worker.submit_command(self.nav_seq, WorkerCommand::SetScreencast(visible));
            }
        } else if visible {
            self.schedule_auto_warm_start(cx);
        }
        cx.notify();
    }

    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }

    pub fn is_audible(&self) -> bool {
        self.audible
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub(crate) fn set_frozen(&mut self, frozen: bool, cx: &mut Context<Self>) {
        if self.frozen == frozen {
            return;
        }
        self.frozen = frozen;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetFrozen(frozen));
            if !frozen && self.visible && !self.warm_lifecycle.is_standby() {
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

    pub(crate) fn history_snapshot(&self) -> (Vec<String>, Option<usize>) {
        self.history.snapshot()
    }

    pub(crate) fn restore_history(&mut self, entries: Vec<String>, cursor: Option<usize>) {
        self.history.restore(entries, cursor);
        let (back, fwd) = self.history.bounds();
        self.can_go_back = back;
        self.can_go_forward = fwd;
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
        self.state.update(cx, |state, cx| {
            state.push_toast(msg, is_error);
            cx.notify();
        });
    }

    pub(super) fn replace_surface(&mut self, next: EngineSurface, cx: &mut Context<Self>) {
        if let EngineSurface::Live(old) = std::mem::replace(&mut self.surface, next) {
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

    /// Opt-in warm-start hook: launches headless Chromium lazily in background
    /// standby (keeping the idle UI intact and respecting the 60 s idle-sleep
    /// teardown) so the first navigation starts immediately.
    pub fn warm_start(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.request_warm_start(true, cx);
    }

    pub(super) fn schedule_auto_warm_start(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox()
            || !self.visible
            || self.worker.is_some()
            || !matches!(self.surface, EngineSurface::Idle)
            || self.warm_start_task.is_some()
        {
            return;
        }
        self.warm_start_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(BROWSER_WARM_START_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.warm_start_task = None;
                this.request_warm_start(false, cx);
            });
        }));
    }

    fn request_warm_start(&mut self, explicit_user_intent: bool, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            if self.warm_lifecycle.is_standby() && explicit_user_intent {
                self.schedule_warm_idle_sleep(cx);
            }
            return;
        }
        if !matches!(self.surface, EngineSurface::Idle)
            || !self
                .warm_lifecycle
                .request_warm_start(self.visible, explicit_user_intent)
        {
            return;
        }
        let seq = self.nav_seq;
        let viewport = self.effective_viewport();
        self.start_worker(seq, StartMode::WarmStandby, viewport, cx);
        if self.worker.is_some() {
            self.schedule_warm_idle_sleep(cx);
        }
    }

    fn schedule_warm_idle_sleep(&mut self, cx: &mut Context<Self>) {
        self.warm_idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(BROWSER_WARM_IDLE_SLEEP)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.warm_idle_task = None;
                if matches!(this.surface, EngineSurface::Idle)
                    && this.warm_lifecycle.on_warm_idle_timeout()
                {
                    let _ = this.teardown_session(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn start_worker(
        &mut self,
        seq: u64,
        mode: StartMode,
        viewport: ViewportSpec,
        cx: &mut Context<Self>,
    ) {
        let is_standby = matches!(mode, StartMode::WarmStandby);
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
        let svg_renderer = cx.svg_renderer();
        let persistent_profile_dir = (!self.mode.is_artifact_sandbox())
            .then(|| self.state.read(cx).runtime.browser_profile_dir());
        let (worker, rx) = match SessionWorker::spawn(WorkerLaunch {
            id: worker_id,
            seq,
            mode,
            viewport,
            dark_mode: self.last_dark_mode,
            visible: self.visible && !is_standby,
            sandbox: self.mode.sandbox_config().cloned(),
            persistent_profile_dir,
            svg: svg_renderer,
        }) {
            Ok(pair) => pair,
            Err(err) => {
                self.warm_lifecycle.on_worker_closed();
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
        if batch.warm_ready {
            self.warm_lifecycle.on_warm_ready();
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
        if let Some((seq, msg, transport_dead)) = batch.error {
            if transport_dead {
                self.teardown_session(cx);
                self.toast(msg, true, cx);
                cx.notify();
                return;
            }
            if self.nav_seq == seq {
                self.toast(msg, true, cx);
            }
        }
        if let Some((seq, state, engine_note)) = batch.fallback
            && self.nav_seq == seq
        {
            self.replace_surface(EngineSurface::Fallback { state, engine_note }, cx);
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
        for url in batch.new_tab_urls {
            self.state
                .update(cx, |s, cx| s.open_new_browser_tab(Some(url), cx));
        }
        if batch.closed {
            self.handle_worker_closed(worker_id, cx);
        }
        cx.notify();
    }

    pub(super) fn teardown_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.bump_nav_seq();
        self.find_seq = self.find_seq.wrapping_add(1);
        self.worker_task = None;
        self.resize_task = None;
        self.find_task = None;
        self.warm_idle_task = None;
        self.warm_start_task = None;
        self.warm_lifecycle.on_worker_closed();
        self.last_synced_desktop_vp = None;
        self.can_go_back = false;
        self.can_go_forward = false;
        self.find_matches = None;
        self.last_inspected = None;
        self.annotate_active = false;
        self.replace_surface(EngineSurface::Idle, cx);
        if let Some(worker) = self.worker.take() {
            worker.shutdown();
            true
        } else {
            false
        }
    }

    fn handle_worker_closed(&mut self, worker_id: u64, cx: &mut Context<Self>) {
        if self.worker.as_ref().map(SessionWorker::id) != Some(worker_id) {
            return;
        }
        self.worker = None;
        self.worker_task = None;
        self.warm_idle_task = None;
        self.warm_lifecycle.on_worker_closed();
        self.can_go_back = false;
        self.can_go_forward = false;
        if matches!(
            self.surface,
            EngineSurface::Live(_) | EngineSurface::Loading { .. }
        ) {
            self.replace_surface(EngineSurface::Idle, cx);
        }
        cx.notify();
    }

    fn apply_live_frame(&mut self, frame: LiveFrame, cx: &mut Context<Self>) {
        if !frame.url.is_empty() && frame.url != "about:blank" {
            self.current_url = Some(frame.url.clone());
            self.pending_url_sync = Some(frame.url.clone());
            self.history.append(&frame.url);
        }
        let (hist_back, hist_fwd) = self.history.bounds();
        self.can_go_back = frame.can_go_back || hist_back;
        self.can_go_forward = frame.can_go_forward || hist_fwd;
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
        let url = self.current_url.clone();
        let title = self.tab_title().map(str::to_owned);
        let (history, history_cursor) = self.history.snapshot();
        let audible = self.audible;
        let muted = self.muted;
        self.state.update(cx, |s, cx| {
            s.apply_browser_tab_patch(
                tab_id,
                crate::state::BrowserTabMetaPatch {
                    url,
                    title,
                    history: Some((history, history_cursor)),
                    audible: Some(audible),
                    muted: Some(muted),
                    lifecycle_state: None,
                },
                cx,
            );
        });
    }
}
