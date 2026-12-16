//! Bounded-worker CDP navigation, viewport, click, scroll, and external URL actions.

use std::time::Duration;

use gpui::{Context, Focusable as _, KeyDownEvent, Window};

use super::cdp_input::key_input_from_gpui;
use super::fetch;
use super::omnibox::format_display_url;
use super::preview_fallback::BrowserNavError;
use super::viewport_hygiene::desktop_viewport_needs_sync;
use super::worker::{StartMode, WorkerCommand};
use super::{BrowserPane, DeviceViewport, EngineSurface};

const RESIZE_SYNC_DEBOUNCE: Duration = Duration::from_millis(100);

impl BrowserPane {
    pub fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.find_open = true;
        self.menu_open = false;
        let has_query = self.find_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            let len = inp.text().len();
            if len > 0 {
                inp.set_selected_range(0..len, cx);
            }
            len > 0
        });
        if has_query {
            self.run_find_in_page(cx);
        }
        cx.notify();
    }

    pub fn focus_address_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.pending_url_select_all = false;
        // A2/KK20: expand host-only display to the full URL synchronously BEFORE setting
        // `url_focused = true` so immediate focus + select-all always selects the full URL.
        if !self.url_dirty
            && let Some(full) = self.current_url.clone()
            && self.url_input.read(cx).value().as_str() != full.as_str()
        {
            self.set_url_input_value(full, window, cx);
        }
        self.url_focused = true;
        let keep_edit = self.url_dirty;
        self.url_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            let len = inp.text().len();
            if !keep_edit && len > 0 {
                inp.set_selected_range(0..len, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn on_url_bar_mouse_down(
        &mut self,
        pos: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.url_input.read(cx).focus_handle(cx).is_focused(window);
        let select = !focused && self.url_input.read(cx).text().len() > 0;
        self.pending_url_select_all = select;
        self.url_mouse_down_pos = select.then_some(pos);
    }

    pub(super) fn on_url_bar_mouse_up(
        &mut self,
        pos: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let down = self.url_mouse_down_pos.take();
        if !std::mem::take(&mut self.pending_url_select_all)
            || down.is_some_and(|s| {
                (f32::from(pos.x) - f32::from(s.x)).abs() > 4.0
                    || (f32::from(pos.y) - f32::from(s.y)).abs() > 4.0
            })
        {
            return;
        }
        let input = self.url_input.clone();
        let pane_ent = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            if pane_ent.read_with(cx, |p, _| p.url_dirty).unwrap_or(true) {
                return;
            }
            input.update(cx, |inp, cx| {
                let len = inp.text().len();
                if len > 0 {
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
                self.pending_preview_focus = false;
                self.replace_surface(
                    EngineSurface::Error(BrowserNavError::classify(raw.trim(), &message)),
                    cx,
                );
                self.sync_tab_meta(cx);
                cx.notify();
                return;
            }
        };
        if !self.mode.allows_navigation_to(&normalized) {
            self.toast("Navigation blocked in sandboxed preview.", true, cx);
            return;
        }
        let show_full = self.state.read(cx).browser_prefs.show_full_url;
        let browser_had_focus = self.url_focused
            || self.preview_focus.is_focused(window)
            || self.pane_focus.contains_focused(window, cx);
        self.url_focused = false;
        let display = format_display_url(&normalized, show_full);
        self.set_url_input_value(display, window, cx);
        self.current_url = Some(normalized.clone());
        if browser_had_focus {
            self.pending_preview_focus = true;
            window.focus(&self.pane_focus, cx);
        }
        self.navigate_live_or_fallback(normalized, cx);
        self.sync_tab_meta(cx);
    }

    pub(super) fn sync_color_scheme(&mut self, cx: &mut Context<Self>) {
        let is_dark = self.state.read(cx).palette().is_dark;
        if is_dark == self.last_dark_mode {
            return;
        }
        self.last_dark_mode = is_dark;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetColorScheme(is_dark));
        }
    }

    pub(super) fn on_measured_bounds_changed(
        &mut self,
        display_scale: f64,
        cx: &mut Context<Self>,
    ) {
        self.display_scale = display_scale.clamp(1.0, 4.0);
        self.sync_desktop_viewport_if_needed(cx);
    }

    pub(super) fn sync_desktop_viewport_if_needed(&mut self, cx: &mut Context<Self>) {
        let next = self.effective_viewport();
        let scale_changed = (self.last_synced_display_scale - next.display_scale).abs() > 0.01;
        if self.viewport != DeviceViewport::Desktop {
            if scale_changed {
                self.last_synced_display_scale = next.display_scale;
                if let Some(worker) = &self.worker {
                    worker.submit_command(self.nav_seq, WorkerCommand::SetViewport(next));
                }
            }
            return;
        }
        if self.measured_container_px().is_none() {
            return;
        }
        if !scale_changed
            && !desktop_viewport_needs_sync(
                self.last_synced_desktop_vp,
                (next.css_width, next.css_height),
            )
        {
            return;
        }
        self.last_synced_desktop_vp = Some((next.css_width, next.css_height));
        self.last_synced_display_scale = next.display_scale;
        if self.worker.is_none() {
            return;
        }
        self.resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SYNC_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.resize_task = None;
                if this.viewport != DeviceViewport::Desktop || this.worker.is_none() {
                    return;
                }
                let vp = this.effective_viewport();
                this.last_synced_desktop_vp = Some((vp.css_width, vp.css_height));
                this.last_synced_display_scale = vp.display_scale;
                if let Some(worker) = &this.worker {
                    worker.submit_command(this.nav_seq, WorkerCommand::SetViewport(vp));
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn cleanup_on_release(&mut self, cx: &mut gpui::App) {
        if let EngineSurface::Live(old) = std::mem::replace(&mut self.surface, EngineSurface::Idle)
        {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
        if let Some(prev) = self.last_live_frame.take() {
            crate::editor::image_tab::drop_render_image(prev.image, cx);
        }
        if let Some(worker) = self.worker.take() {
            worker.shutdown();
        }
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

    pub(super) fn stop_loading(&mut self, cx: &mut Context<Self>) {
        if !self.nav.loading && !matches!(self.surface, EngineSurface::BlankPage) {
            return;
        }
        let prev_nav_id = self.nav.navigation_id.unwrap_or(self.nav_seq);
        let seq = self.bump_nav_seq();
        self.settle_nav_aborted(prev_nav_id, true, cx);
        if let Some(worker) = &self.worker {
            worker.stop_loading_immediately();
            worker.submit_command(seq, WorkerCommand::StopLoading);
            worker.submit_command(seq, WorkerCommand::CaptureFrame);
            if let Some(prev) = self.last_live_frame.clone() {
                self.replace_surface(EngineSurface::Live(prev), cx);
            } else {
                self.replace_surface(EngineSurface::Idle, cx);
            }
        } else {
            self.replace_surface(EngineSurface::Idle, cx);
        }
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub(super) fn navigate_live_or_fallback(&mut self, url: String, cx: &mut Context<Self>) {
        let seq = self.bump_nav_seq();
        if !self.mode.is_artifact_sandbox()
            && let Some(clean) = super::omnibox_rules::sanitize_history_url(&url)
        {
            self.nav.start(seq, &clean);
        }
        self.nav.loading = true;
        let was_standby = std::mem::take(&mut self.standby);
        // EE1: keep the last live page visible during subsequent navigations; show only the
        // plain page background on a brand-new tab's first load (never "Loading…" or raw URL).
        if !matches!(self.surface, EngineSurface::Live(_)) {
            self.replace_surface(EngineSurface::BlankPage, cx);
        }
        if let Some(worker) = &self.worker {
            worker.submit_command(seq, WorkerCommand::Navigate(url));
            if was_standby && self.visible {
                worker.submit_command(seq, WorkerCommand::SetScreencast(true));
            }
        } else {
            let viewport = self.effective_viewport();
            self.start_worker(seq, StartMode::Navigate(url), viewport, cx);
        }
        self.sync_tab_meta(cx);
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
        if self.mode.is_artifact_sandbox() || !self.can_go_back || self.worker.is_none() {
            return;
        }
        self.submit_nav_cmd(WorkerCommand::GoBack, cx);
    }

    pub(super) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() || !self.can_go_forward || self.worker.is_none() {
            return;
        }
        self.submit_nav_cmd(WorkerCommand::GoForward, cx);
    }

    pub(super) fn reload_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worker.is_some() && !self.standby {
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
        self.last_synced_desktop_vp = (self.viewport == DeviceViewport::Desktop)
            .then_some((viewport.css_width, viewport.css_height));
        self.last_synced_display_scale = viewport.display_scale;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetViewport(viewport));
        }
        cx.notify();
    }

    pub(super) fn dispatch_click(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::Click(x, y));
        }
        cx.notify();
    }

    pub(super) fn dispatch_open_link_at(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::OpenLinkAt(x, y));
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

    pub(super) fn dispatch_text_input(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if text.is_empty() || !self.is_live() || self.menu_open || self.autofill_open {
            return false;
        }
        tracing::debug!(len = text.len(), "browser preview dispatch_text_input");
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::InsertText(text.to_owned()));
        }
        cx.notify();
        true
    }

    pub(super) fn dispatch_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.is_live()
            || self.menu_open
            || self.autofill_open
            || super::keys::reserved_browser_chord(ev).is_some()
        {
            return false;
        }
        let m = &ev.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        if primary && !m.alt && !m.shift && ev.keystroke.key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                return self.dispatch_text_input(&text, cx);
            }
            return true;
        }
        let Some(spec) = key_input_from_gpui(ev) else {
            return false;
        };
        tracing::debug!(key = %spec.key, mods = spec.modifiers, has_text = spec.text.is_some(), "browser preview dispatch_key");
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::Key(spec));
        }
        cx.notify();
        true
    }
}
