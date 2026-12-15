//! Bounded-worker CDP navigation, viewport, click, scroll, and external URL actions.

use std::time::Duration;

use gpui::{Context, Focusable as _, KeyDownEvent, Window};
use gpui_component::input::InputEvent;

use super::cdp_input::key_input_from_gpui;
use super::fetch::{self, PreviewState};
use super::viewport_hygiene::desktop_viewport_needs_sync;
use super::worker::{StartMode, WorkerCommand};
use super::{BrowserPane, DeviceViewport, EngineSurface};

const RESIZE_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);

impl BrowserPane {
    pub(super) fn on_url_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.warm_start(cx);
                if !self.url_focused {
                    self.url_focused = true;
                    if !self.pending_url_select_all {
                        let input = self.url_input.clone();
                        window.defer(cx, move |_, cx| {
                            input.update(cx, |inp, cx| {
                                let n = inp.text().len();
                                if n > 0 && inp.selected_range().is_empty() {
                                    inp.set_selected_range(0..n, cx);
                                }
                            });
                        });
                    }
                }
            }
            InputEvent::Blur => {
                self.url_focused = false;
                self.pending_url_select_all = false;
            }
            InputEvent::Change => {
                self.pending_url_select_all = false;
            }
            InputEvent::PressEnter { .. } => {
                self.pending_url_select_all = false;
                let raw = self.url_input.read(cx).value().to_string();
                self.load_url(raw, window, cx);
            }
        }
    }

    pub fn focus_address_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.pending_url_select_all = false;
        self.url_focused = true;
        self.url_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            let len = inp.text().len();
            if len > 0 {
                inp.set_selected_range(0..len, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn on_url_bar_mouse_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_focused = self.url_input.read(cx).focus_handle(cx).is_focused(window);
        if !already_focused && self.url_input.read(cx).text().len() > 0 {
            self.pending_url_select_all = true;
        }
    }

    pub(super) fn on_url_bar_mouse_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.pending_url_select_all) {
            return;
        }
        let input = self.url_input.clone();
        window.defer(cx, move |_, cx| {
            input.update(cx, |inp, cx| {
                let len = inp.text().len();
                if len > 0 && inp.selected_range().is_empty() {
                    inp.set_selected_range(0..len, cx);
                }
            });
        });
    }

    pub fn load_url(&mut self, raw: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.clear_autofill_state();
        let normalized = match fetch::validate_and_normalize_url(&raw) {
            Ok(url) => url.to_string(),
            Err(message) => {
                self.replace_surface(
                    EngineSurface::Fallback {
                        state: PreviewState::Error {
                            url: raw.trim().to_owned(),
                            message,
                        },
                        engine_note: None,
                    },
                    cx,
                );
                cx.notify();
                return;
            }
        };
        if !self.mode.allows_navigation_to(&normalized) {
            self.toast("Navigation blocked in sandboxed preview.", true, cx);
            return;
        }
        self.url_input.update(cx, |input, cx| {
            input.set_value(normalized.clone(), window, cx)
        });
        self.current_url = Some(normalized.clone());
        self.sync_tab_meta(cx);
        self.navigate_live_or_fallback(normalized, cx);
    }
    pub(super) fn sync_color_scheme(&mut self, cx: &mut Context<Self>) {
        let is_dark = self.state.read(cx).palette().is_dark;
        if is_dark == self.last_dark_mode {
            return;
        }
        self.last_dark_mode = is_dark;
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::SetColorScheme(is_dark));
            }
        }
    }

    pub(super) fn sync_desktop_viewport_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.viewport != DeviceViewport::Desktop || self.worker.is_none() {
            return;
        }
        if self.measured_container_px().is_none() {
            return;
        }
        let next = self.effective_viewport();
        if !desktop_viewport_needs_sync(self.last_synced_desktop_vp, (next.0, next.1)) {
            return;
        }
        self.last_synced_desktop_vp = Some((next.0, next.1));
        self.resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SYNC_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.resize_task = None;
                if this.viewport != DeviceViewport::Desktop || this.worker.is_none() {
                    return;
                }
                let vp = this.effective_viewport();
                this.last_synced_desktop_vp = Some((vp.0, vp.1));
                let seq = this.bump_nav_seq();
                if let Some(worker) = &this.worker {
                    worker.submit_command(seq, WorkerCommand::SetViewport(vp));
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn open_external(&mut self, raw: String, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.menu_open = false;
        match fetch::validate_and_normalize_url(&raw) {
            Ok(parsed) => cx.open_url(parsed.as_str()),
            Err(err) => self.toast(err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn launch_live_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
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
        let was_standby = self.warm_lifecycle.is_standby();
        self.warm_idle_task = None;
        self.warm_start_task = None;
        self.warm_lifecycle.on_navigate();
        self.replace_surface(
            EngineSurface::Loading {
                url: "about:blank".to_owned(),
                message: if self.worker.is_some() {
                    "Opening live preview...".to_owned()
                } else {
                    "Launching live Chromium engine...".to_owned()
                },
            },
            cx,
        );
        if let Some(worker) = &self.worker {
            worker.submit_command(seq, WorkerCommand::CaptureFrame);
            if was_standby && self.visible {
                worker.submit_command(seq, WorkerCommand::SetScreencast(true));
            }
        } else {
            let viewport = self.effective_viewport();
            self.start_worker(seq, StartMode::BlankLive, viewport, cx);
        }
        cx.notify();
    }

    pub(super) fn navigate_live_or_fallback(&mut self, url: String, cx: &mut Context<Self>) {
        let seq = self.bump_nav_seq();
        let was_standby = self.warm_lifecycle.is_standby();
        self.warm_idle_task = None;
        self.warm_start_task = None;
        self.warm_lifecycle.on_navigate();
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
            if was_standby && self.visible {
                worker.submit_command(seq, WorkerCommand::SetScreencast(true));
            }
        } else {
            let viewport = self.effective_viewport();
            self.start_worker(seq, StartMode::Navigate(url), viewport, cx);
        }
        cx.notify();
    }

    fn submit_nav_cmd(&mut self, cmd: WorkerCommand, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, cmd);
            }
        }
        cx.notify();
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let native_back = matches!(&self.surface, EngineSurface::Live(f) if f.can_go_back);
        if native_back && self.worker.is_some() {
            let _ = self.history.step(-1);
            self.submit_nav_cmd(WorkerCommand::GoBack, cx);
        } else if let Some(target) = self.history.step(-1) {
            self.current_url = Some(target.clone());
            self.pending_url_sync = Some(target.clone());
            self.navigate_live_or_fallback(target, cx);
        }
    }

    pub(super) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let native_fwd = matches!(&self.surface, EngineSurface::Live(f) if f.can_go_forward);
        if native_fwd && self.worker.is_some() {
            let _ = self.history.step(1);
            self.submit_nav_cmd(WorkerCommand::GoForward, cx);
        } else if let Some(target) = self.history.step(1) {
            self.current_url = Some(target.clone());
            self.pending_url_sync = Some(target.clone());
            self.navigate_live_or_fallback(target, cx);
        }
    }

    pub(super) fn reload_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worker.is_some() && !self.warm_lifecycle.is_standby() {
            self.submit_nav_cmd(WorkerCommand::Reload, cx);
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
        self.resize_task = None;
        let viewport = self.effective_viewport();
        self.last_synced_desktop_vp =
            (self.viewport == DeviceViewport::Desktop).then_some((viewport.0, viewport.1));
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::SetViewport(viewport));
            }
        }
        cx.notify();
    }

    pub(super) fn dispatch_click(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        self.submit_nav_cmd(WorkerCommand::Click(x, y), cx);
    }

    pub(super) fn dispatch_open_link_at(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.submit_nav_cmd(WorkerCommand::OpenLinkAt(x, y), cx);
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
        if !self.is_live()
            || self.menu_open
            || self.autofill_open
            || super::keys::reserved_browser_chord(ev).is_some()
        {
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
        self.warm_lifecycle.on_user_stop();
        let had_worker = self.teardown_session(cx);
        if had_worker {
            self.toast("Live browser engine stopped (0 MB idle).", false, cx);
        }
        cx.notify();
    }
}
