//! Bounded-worker CDP navigation, viewport, click, scroll, external URL, and lifecycle actions.

use gpui::{Context, KeyDownEvent, Window};

use super::cdp_input::key_input_from_gpui;
use super::fetch;
use super::worker::{SessionWorker, ViewportSpec, WorkerBatch, WorkerCommand};
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame};

impl BrowserPane {
    pub(super) fn replace_surface(&mut self, next: EngineSurface, cx: &mut Context<Self>) {
        if let EngineSurface::Live(old) = std::mem::replace(&mut self.surface, next) {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
    }

    pub(super) fn effective_viewport(&self) -> (u32, u32, f64, bool) {
        let (base_w, base_h) = self.viewport.dimensions(self.rotated);
        let scale = (f64::from(self.zoom_pct) / 100.0).clamp(0.5, 2.0);
        let w = (f64::from(base_w) / scale).round().clamp(240.0, 2560.0) as u32;
        let h = (f64::from(base_h) / scale).round().clamp(240.0, 2560.0) as u32;
        (w, h, scale, self.viewport.is_mobile())
    }

    pub(super) fn open_external(&mut self, raw: String, cx: &mut Context<Self>) {
        self.menu_open = false;
        match fetch::validate_and_normalize_url(&raw) {
            Ok(parsed) => cx.open_url(parsed.as_str()),
            Err(err) => self.toast(err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn launch_live_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        let raw = self.url_input.read(cx).value().trim().to_owned();
        if !raw.is_empty() {
            self.load_url(raw, window, cx);
            return;
        }
        if let Some(url) = self.current_url.clone() {
            self.load_url(url, window, cx);
            return;
        }
        let seq = self.bump_nav_seq();
        let viewport = self.effective_viewport();
        self.replace_surface(
            EngineSurface::Loading {
                url: "about:blank".to_owned(),
                message: "Launching live Chromium engine...".to_owned(),
            },
            cx,
        );
        self.start_worker(seq, None, viewport, cx);
        cx.notify();
    }

    pub(super) fn navigate_live_or_fallback(&mut self, url: String, cx: &mut Context<Self>) {
        let seq = self.bump_nav_seq();
        let msg = if self.worker.is_some() {
            "Navigating live engine..."
        } else {
            "Launching live Chromium engine..."
        };
        self.replace_surface(
            EngineSurface::Loading {
                url: url.clone(),
                message: msg.to_owned(),
            },
            cx,
        );
        if let Some(worker) = &self.worker {
            worker.submit_command(seq, WorkerCommand::Navigate(url));
        } else {
            let viewport = self.effective_viewport();
            self.start_worker(seq, Some(url), viewport, cx);
        }
        cx.notify();
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::GoBack);
            }
        }
        cx.notify();
    }

    pub(super) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::GoForward);
            }
        }
        cx.notify();
    }

    pub(super) fn reload_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::Reload);
            }
            cx.notify();
            return;
        }
        let raw = self.url_input.read(cx).value().to_string();
        let target = if raw.trim().is_empty() {
            self.current_url.clone().unwrap_or_default()
        } else {
            raw
        };
        if !target.is_empty() {
            self.load_url(target, window, cx);
        }
    }

    pub(super) fn set_viewport_mode(&mut self, mode: DeviceViewport, cx: &mut Context<Self>) {
        self.viewport = mode;
        self.apply_viewport_change(cx);
    }

    pub(super) fn toggle_rotate(&mut self, cx: &mut Context<Self>) {
        self.rotated = !self.rotated;
        self.apply_viewport_change(cx);
    }

    pub(super) fn adjust_zoom(&mut self, delta: i32, cx: &mut Context<Self>) {
        let next = (self.zoom_pct as i32 + delta).clamp(50, 200) as u32;
        if next != self.zoom_pct {
            self.zoom_pct = next;
            self.apply_viewport_change(cx);
        }
    }

    pub(super) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        if self.zoom_pct != 100 {
            self.zoom_pct = 100;
            self.apply_viewport_change(cx);
        }
    }

    fn apply_viewport_change(&mut self, cx: &mut Context<Self>) {
        let viewport = self.effective_viewport();
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::SetViewport(viewport));
            }
        }
        cx.notify();
    }

    pub(super) fn dispatch_click(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::Click(x, y));
            }
        }
        cx.notify();
    }

    pub(super) fn dispatch_scroll(
        &mut self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        _cx: &mut Context<Self>,
    ) {
        if let Some(worker) = &self.worker {
            worker.submit_scroll(self.nav_seq, x, y, dx, dy);
        }
    }

    pub(super) fn dispatch_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.is_live() || self.menu_open || self.autofill_open {
            return false;
        }
        let Some(spec) = key_input_from_gpui(ev) else {
            return false;
        };
        let seq = self.bump_nav_seq();
        if let Some(worker) = &self.worker {
            worker.submit_command(seq, WorkerCommand::Key(spec));
        }
        cx.notify();
        true
    }

    pub(super) fn stop_live_engine(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        let had_worker = self.teardown_session(cx);
        if had_worker {
            self.toast("Live browser engine stopped (0 MB idle).", false, cx);
        }
        cx.notify();
    }

    fn start_worker(
        &mut self,
        seq: u64,
        url: Option<String>,
        viewport: ViewportSpec,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = self.worker.take() {
            old.shutdown();
        }
        self.worker_task = None;
        self.worker_seq = self.worker_seq.wrapping_add(1);
        let worker_id = self.worker_seq;
        let svg_renderer = cx.svg_renderer();
        let (worker, rx) =
            match SessionWorker::spawn(worker_id, seq, url, viewport, self.visible, svg_renderer) {
                Ok(pair) => pair,
                Err(err) => {
                    self.replace_surface(EngineSurface::Idle, cx);
                    self.toast(err, true, cx);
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
        if let Some((seq, outcome)) = batch.inspect
            && self.nav_seq == seq
        {
            match outcome {
                Ok(el) => self.push_inspected_context(el, cx),
                Err(err) => self.toast(err, true, cx),
            }
        }
        if batch.closed {
            self.handle_worker_closed(worker_id, cx);
        }
        cx.notify();
    }

    fn teardown_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.bump_nav_seq();
        self.find_seq = self.find_seq.wrapping_add(1);
        self.worker_task = None;
        self.find_task = None;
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
        self.can_go_back = frame.can_go_back;
        self.can_go_forward = frame.can_go_forward;
        if !frame.url.is_empty() && frame.url != "about:blank" {
            self.current_url = Some(frame.url.clone());
            self.pending_url_sync = Some(frame.url.clone());
        }
        self.replace_surface(EngineSurface::Live(frame), cx);
        if self.find_open {
            self.run_find_in_page(cx);
        }
    }

    fn bump_nav_seq(&mut self) -> u64 {
        self.nav_seq = self.nav_seq.wrapping_add(1);
        self.nav_seq
    }

    pub(super) fn toast(&self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        let msg = message.into();
        self.state.update(cx, |state, cx| {
            state.push_toast(msg, is_error);
            cx.notify();
        });
    }
}
