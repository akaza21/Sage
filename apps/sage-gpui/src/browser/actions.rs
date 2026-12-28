//! Bounded-worker CDP navigation, viewport, click, scroll, and external URL actions.

use std::time::Duration;

use gpui::{Context, KeyDownEvent, Window};
use gpui_component::input::InputState;

use super::cdp_input::key_input_from_gpui;
use super::fetch;
use super::omnibox::format_display_url;
use super::preview_fallback::BrowserNavError;
use super::viewport_hygiene::desktop_viewport_needs_sync;
use super::warm_start::ViewportSpec;
use super::worker::{StartMode, WorkerCommand};
use super::{BrowserPane, DeviceViewport, EngineSurface};
use crate::ui::toast;

const RESIZE_SYNC_INTERVAL: Duration = Duration::from_millis(100);

pub(super) fn select_all(input: &mut InputState, cx: &mut Context<InputState>) {
    let len = input.text().len();
    if len > 0 {
        input.set_selected_range(0..len, cx);
    }
}

pub(super) fn is_primary_chord(ev: &KeyDownEvent, key: &str) -> bool {
    let m = &ev.keystroke.modifiers;
    let primary = if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    primary && !m.alt && !m.shift && ev.keystroke.key.eq_ignore_ascii_case(key)
}

impl BrowserPane {
    pub fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.find_open = true;
        self.menu_open = false;
        self.find_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            select_all(inp, cx);
        });
        if !self.find_input.read(cx).value().is_empty() {
            self.run_find_in_page(cx);
        }
        cx.notify();
    }

    pub fn focus_address_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.warm_start(cx);
        self.show_full_url(window, cx);
        self.url_focused = true;
        self.url_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            select_all(inp, cx);
        });
        cx.notify();
    }

    /// LL1/KK20: expand host-only display to the full URL and select-all synchronously on focus
    /// before any following key event is dispatched so immediate typing replaces the URL.
    pub(super) fn show_full_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.url_dirty
            && let Some(full) = self.current_url.clone()
            && self.url_input.read(cx).value().as_str() != full.as_str()
        {
            self.set_url_input_value(full, window, cx);
        }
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
            toast(
                &self.state,
                "Navigation blocked in sandboxed preview.",
                true,
                cx,
            );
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
            self.take_keyboard(window, cx);
        }
        self.navigate_live_or_fallback(normalized, cx);
    }

    pub(crate) fn take_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_preview_focus = true;
        window.focus(&self.pane_focus, cx);
        cx.notify();
    }

    pub(super) fn send_worker(&self, cmd: WorkerCommand) {
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, cmd);
        }
    }

    pub(super) fn sync_color_scheme(&mut self, cx: &mut Context<Self>) {
        let is_dark = self.state.read(cx).palette().is_dark;
        if is_dark == self.last_dark_mode {
            return;
        }
        self.last_dark_mode = is_dark;
        if matches!(&self.surface, EngineSurface::Snapshot(f) if f.dark_mode != is_dark) {
            self.replace_surface(EngineSurface::BlankPage, cx);
        }
        self.send_worker(WorkerCommand::SetColorScheme(is_dark));
    }

    pub(super) fn on_measured_bounds_changed(
        &mut self,
        display_scale: f64,
        cx: &mut Context<Self>,
    ) {
        self.display_scale = display_scale.clamp(1.0, 4.0);
        self.sync_desktop_viewport_if_needed(cx);
        self.flush_pending_wake_capture(cx);
    }

    pub(super) fn sync_desktop_viewport_if_needed(&mut self, cx: &mut Context<Self>) {
        let next = self.effective_viewport();
        let scale_changed = (self.last_synced_display_scale - next.display_scale).abs() > 0.01;
        if self.viewport != DeviceViewport::Desktop {
            if scale_changed {
                self.last_synced_display_scale = next.display_scale;
                self.send_worker(WorkerCommand::SetViewport(next));
            }
            return;
        }
        let vp_changed = desktop_viewport_needs_sync(
            self.last_synced_desktop_vp,
            (next.css_width, next.css_height),
        );
        if self.measured_container_px().is_none() || (!scale_changed && !vp_changed) {
            return;
        }
        if self.worker.is_none() {
            self.remember_synced_viewport(&next);
            return;
        }
        if !self.visible || self.frozen {
            return;
        }
        if self.resize_task.is_some() {
            self.resize_trailing_pending = true;
            return;
        }
        self.send_desktop_viewport(next, cx);
    }

    fn remember_synced_viewport(&mut self, vp: &ViewportSpec) {
        self.last_synced_desktop_vp =
            (self.viewport == DeviceViewport::Desktop).then_some((vp.css_width, vp.css_height));
        self.last_synced_display_scale = vp.display_scale;
    }

    fn send_desktop_viewport(&mut self, vp: ViewportSpec, cx: &mut Context<Self>) {
        self.clear_resize_state();
        self.remember_synced_viewport(&vp);
        self.send_worker(WorkerCommand::SetViewport(vp));
        self.resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SYNC_INTERVAL).await;
            let _ = this.update(cx, |this, cx| this.finish_resize_cooldown(cx));
        }));
    }

    fn finish_resize_cooldown(&mut self, cx: &mut Context<Self>) {
        self.resize_task = None;
        let active = self.viewport == DeviceViewport::Desktop && self.visible && !self.frozen;
        if !std::mem::take(&mut self.resize_trailing_pending) || !active || self.worker.is_none() {
            return;
        }
        let next = self.effective_viewport();
        if self.last_synced_desktop_vp != Some((next.css_width, next.css_height))
            || (self.last_synced_display_scale - next.display_scale).abs() > 0.01
        {
            self.send_desktop_viewport(next, cx);
        }
    }

    pub(super) fn cleanup_on_release(&mut self, cx: &mut gpui::App) {
        let old = std::mem::replace(&mut self.surface, EngineSurface::Idle);
        super::snapshot_surface::drop_replaced_surface(old, None, cx);
        self.release_tab_ram_snapshot(cx);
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
            Err(err) => toast(&self.state, err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn stop_loading(&mut self, cx: &mut Context<Self>) {
        if !self.nav.loading && !self.surface.is_waking_or_blank() {
            return;
        }
        let prev_nav_id = self.nav.navigation_id.unwrap_or(self.nav_seq);
        let seq = self.bump_nav_seq();
        self.settle_nav_aborted(prev_nav_id, true, cx);
        let next_surface = if let Some(worker) = &self.worker {
            worker.stop_loading_immediately();
            worker.submit_command(seq, WorkerCommand::StopLoading);
            worker.submit_command(seq, WorkerCommand::CaptureFrame);
            self.last_live_frame
                .clone()
                .map_or(EngineSurface::Idle, EngineSurface::Live)
        } else {
            EngineSurface::Idle
        };
        self.replace_surface(next_surface, cx);
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub(super) fn navigate_live_or_fallback(&mut self, url: String, cx: &mut Context<Self>) {
        self.exit_comment_mode(cx);
        let seq = self.bump_nav_seq();
        if !self.mode.is_artifact_sandbox()
            && super::omnibox_rules::sanitize_history_url(&url).is_some()
        {
            self.nav.start(seq);
        }
        (self.nav.loading, self.opening_seq) = (true, Some(seq));
        let was_standby = std::mem::take(&mut self.standby);
        // EE1: keep the last live page visible during subsequent navigations; show only the
        // plain page background on a brand-new tab's first load (never "Loading…" or raw URL).
        if !self.surface.is_painted() {
            self.replace_surface(EngineSurface::BlankPage, cx);
        }
        if let Some(worker) = &self.worker {
            worker.leave_page();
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

    pub(super) fn submit_nav_cmd(&mut self, cmd: WorkerCommand, cx: &mut Context<Self>) {
        self.exit_comment_mode(cx);
        if let Some(worker) = &self.worker {
            worker.leave_page();
            (self.nav.loading, self.opening_seq) = (true, Some(self.bump_nav_seq()));
            self.send_worker(cmd);
            self.sync_tab_meta(cx);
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
        self.set_zoom_pct((self.zoom_pct as i32 + delta).clamp(50, 200) as u32, cx);
    }

    pub(super) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom_pct(100, cx);
    }

    fn set_zoom_pct(&mut self, next: u32, cx: &mut Context<Self>) {
        if next != self.zoom_pct {
            self.zoom_pct = next;
            self.apply_viewport_change(cx);
        }
    }

    fn apply_viewport_change(&mut self, cx: &mut Context<Self>) {
        self.clear_resize_state();
        let viewport = self.effective_viewport();
        self.remember_synced_viewport(&viewport);
        self.send_worker(WorkerCommand::SetViewport(viewport));
        cx.notify();
    }

    pub(super) fn dispatch_pointer(
        &mut self,
        kind: &'static str,
        x: f64,
        y: f64,
        click_count: u32,
        capture: bool,
        cx: &mut Context<Self>,
    ) {
        self.note_person_input();
        self.send_worker(WorkerCommand::Pointer {
            kind,
            x,
            y,
            click_count,
            capture,
        });
        cx.notify();
    }

    pub(super) fn dispatch_save_link_as(&mut self, href: String, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.send_worker(WorkerCommand::SaveLinkAs(href));
        cx.notify();
    }

    pub(super) fn dispatch_open_link_at(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.send_worker(WorkerCommand::OpenLinkAt(x, y));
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
        self.send_worker(WorkerCommand::InsertText(text.to_owned()));
        cx.notify();
        true
    }

    pub(super) fn dispatch_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.is_live() || self.menu_open || self.autofill_open {
            return false;
        }
        if self.intercept_sandbox_copy(ev) {
            return true;
        }
        if is_primary_chord(ev, "v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                return self.dispatch_text_input(&text, cx);
            }
            return true;
        }
        let Some(spec) = key_input_from_gpui(ev) else {
            return false;
        };
        tracing::debug!(key = %spec.key, mods = spec.modifiers, has_text = spec.text.is_some(), "browser preview dispatch_key");
        self.note_person_input();
        self.send_worker(WorkerCommand::Key(spec));
        cx.notify();
        true
    }
}
