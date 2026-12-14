//! Mouse selection (`T2`), SGR mouse & wheel forwarding (`T3`), copy/select-all, and
//! multi-line paste guard (`T5`) handlers for `TerminalDock`.

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::{Point as GridPoint, Side};
use alacritty_terminal::term::TermMode;
use gpui::{
    ClipboardItem, Context, Focusable as _, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window, px,
};

use super::TerminalDock;
use super::ansi::extract_visible_text;
use super::is_terminal_visible_in_ui;
use super::links::{activate_terminal_link, detect_link_at_cell};
use super::render::{VIEWPORT_PAD_X, VIEWPORT_PAD_Y};
use super::selection::{
    encode_sgr_mouse, encode_wheel_for_mode, is_selection_empty, mouse_button_code,
    needs_multiline_paste_guard, pixel_to_grid_point, select_all, selected_text,
    should_forward_mouse, start_selection, update_selection,
};
use super::vt_keys::{
    encode_keystroke_with_mode, is_copy_shortcut, is_find_shortcut, is_paste_shortcut,
    is_toggle_dock_shortcut, wrap_bracketed_paste,
};

impl TerminalDock {
    fn viewport_local_point(&self, window_pos: Point<Pixels>) -> (f32, f32) {
        let geom = self.viewport_geom.get();
        let x = f32::from(window_pos.x - geom.origin.x);
        let y = f32::from(window_pos.y - geom.origin.y);
        (x, y)
    }

    fn grid_coords_for_position(
        &self,
        window_pos: Point<Pixels>,
    ) -> Option<(GridPoint, Side, usize, usize)> {
        let tab = self.active_tab()?;
        let geom = self.viewport_geom.get();
        let (raw_x, raw_y) = self.viewport_local_point(window_pos);
        let local_x = (raw_x - VIEWPORT_PAD_X).max(0.0);
        let local_y = (raw_y - VIEWPORT_PAD_Y).max(0.0);
        let grid = tab.term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let display_offset = grid.display_offset();
        let line_h = geom.line_height.max(1.0);
        let (pt, side) = pixel_to_grid_point(
            local_x,
            local_y,
            cols,
            rows,
            geom.cell_width,
            line_h,
            display_offset,
        );
        let screen_row = ((local_y / line_h).floor().max(0.0) as usize).min(rows.saturating_sub(1));
        Some((pt, side, pt.column.0, screen_row))
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.other_projects_menu_open = false;
        window.focus(&self.focus_handle, cx);

        if event.button == MouseButton::Right {
            let forward = self
                .active_tab()
                .is_some_and(|tab| should_forward_mouse(*tab.term.mode(), event.modifiers.shift));
            if forward {
                self.context_menu_pos = None;
                self.forward_mouse_button(event.button, event.position, true, event.modifiers, cx);
            } else {
                let (lx, ly) = self.viewport_local_point(event.position);
                self.context_menu_pos = Some(Point::new(px(lx), px(ly)));
                cx.stop_propagation();
            }
            cx.notify();
            return;
        }

        self.context_menu_pos = None;
        if event.button == MouseButton::Middle {
            let forward = self
                .active_tab()
                .is_some_and(|tab| should_forward_mouse(*tab.term.mode(), event.modifiers.shift));
            if forward {
                self.forward_mouse_button(event.button, event.position, true, event.modifiers, cx);
            }
            cx.notify();
            return;
        }

        if event.button != MouseButton::Left {
            cx.notify();
            return;
        }

        let Some((pt, side, col, row)) = self.grid_coords_for_position(event.position) else {
            cx.notify();
            return;
        };
        let forward = self
            .active_tab()
            .is_some_and(|tab| should_forward_mouse(*tab.term.mode(), event.modifiers.shift));
        let link_mod = event.modifiers.control || event.modifiers.platform;
        if link_mod
            && !forward
            && let Some(target) = self
                .active_tab()
                .and_then(|tab| detect_link_at_cell(&tab.term, pt))
        {
            activate_terminal_link(&self.state, target, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if forward {
            self.selecting = false;
            if let Some(code) = mouse_button_code(MouseButton::Left) {
                let bytes = encode_sgr_mouse(code, col, row, true, event.modifiers);
                self.write_active_bytes(bytes, cx);
            }
        } else if let Some(tab) = self.active_tab_mut() {
            start_selection(&mut tab.term, pt, side, event.click_count);
            self.selecting = true;
        }
        cx.notify();
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting {
            if event.pressed_button != Some(MouseButton::Left) {
                self.selecting = false;
                return;
            }
            if let Some((pt, side, _, _)) = self.grid_coords_for_position(event.position)
                && let Some(tab) = self.active_tab_mut()
            {
                update_selection(&mut tab.term, pt, side);
                cx.notify();
            }
            return;
        }

        if event.modifiers.shift {
            return;
        }
        let Some(mode) = self.active_tab().map(|tab| tab.term.mode()) else {
            return;
        };
        let report = if mode.contains(TermMode::MOUSE_MOTION) {
            true
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            event.pressed_button.is_some()
        } else {
            false
        };
        if !report {
            return;
        }
        if let Some((_, _, col, row)) = self.grid_coords_for_position(event.position) {
            let btn = event
                .pressed_button
                .and_then(mouse_button_code)
                .unwrap_or(3);
            let bytes = encode_sgr_mouse(btn | 32, col, row, true, event.modifiers);
            self.write_active_bytes(bytes, cx);
        }
    }

    pub(super) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && self.selecting {
            self.selecting = false;
            if let Some(tab) = self.active_tab_mut()
                && is_selection_empty(&tab.term)
            {
                tab.term.selection = None;
            }
            cx.notify();
            return;
        }

        let forward = self
            .active_tab()
            .is_some_and(|tab| should_forward_mouse(*tab.term.mode(), event.modifiers.shift));
        if forward {
            self.forward_mouse_button(event.button, event.position, false, event.modifiers, cx);
        }
    }

    fn forward_mouse_button(
        &mut self,
        button: MouseButton,
        pos: Point<Pixels>,
        pressed: bool,
        mods: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(code) = mouse_button_code(button) else {
            return;
        };
        if let Some((_, _, col, row)) = self.grid_coords_for_position(pos) {
            let bytes = encode_sgr_mouse(code, col, row, pressed, mods);
            self.write_active_bytes(bytes, cx);
        }
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_h = self.viewport_geom.get().line_height.max(1.0);
        let delta = match event.delta {
            ScrollDelta::Lines(pt) => pt.y.round() as i32,
            ScrollDelta::Pixels(pt) => (f32::from(pt.y) / line_h).round() as i32,
        };
        if delta == 0 {
            return;
        }
        let coords = self.grid_coords_for_position(event.position);
        let (col, row) = coords.map_or((0, 0), |(_, _, c, r)| (c, r));
        let scroll_up = delta > 0;
        let steps = delta.unsigned_abs().clamp(1, 5);

        let forwarded = self.active_tab().and_then(|tab| {
            encode_wheel_for_mode(*tab.term.mode(), scroll_up, col, row, event.modifiers)
        });
        if let Some(bytes) = forwarded {
            let mut batch = Vec::with_capacity(bytes.len() * steps as usize);
            for _ in 0..steps {
                batch.extend_from_slice(&bytes);
            }
            self.write_active_bytes(batch, cx);
            return;
        }

        if let Some(tab) = self.active_tab_mut() {
            tab.term.scroll_display(Scroll::Delta(delta));
            cx.notify();
        }
    }

    pub(super) fn copy_selection_or_visible(&self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let text = selected_text(&tab.term).unwrap_or_else(|| extract_visible_text(&tab.term));
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn select_all_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            select_all(&mut tab.term);
            cx.notify();
        }
    }

    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let Some(tab) = self.active_tab() else {
            return;
        };
        let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
        if needs_multiline_paste_guard(&text, bracketed) {
            self.pending_paste = Some(text);
            cx.notify();
            return;
        }
        self.write_paste_text(&text, cx);
    }

    pub(super) fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.write_paste_text(&text, cx);
            cx.notify();
        }
    }

    fn write_paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let wrote = {
            let Some(tab) = self.active_tab_mut() else {
                return;
            };
            let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
            let payload = wrap_bracketed_paste(text, bracketed);
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(payload)
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    pub(super) fn write_active_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let wrote = match self.active_tab_mut() {
            Some(tab) => tab.pty.write_bytes(bytes),
            None => return,
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find_focused =
            self.find_open && self.find_input.read(cx).focus_handle(cx).is_focused(window);
        let rename_focused = self.renaming_tab.is_some()
            && self
                .rename_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        if find_focused || rename_focused {
            if find_focused && event.keystroke.key.eq_ignore_ascii_case("escape") {
                self.close_find(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.handle_keystroke(&event.keystroke, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_terminal_visible_in_ui(self.state.read(cx)) || is_toggle_dock_shortcut(keystroke) {
            return false;
        }
        if keystroke.key.eq_ignore_ascii_case("escape")
            && (self.context_menu_pos.take().is_some()
                || self.pending_paste.take().is_some()
                || std::mem::take(&mut self.find_open))
        {
            self.find_matches.clear();
            self.find_active_idx = 0;
            cx.notify();
            return true;
        }
        if is_find_shortcut(keystroke) {
            self.open_find(cx);
            return true;
        }
        if is_copy_shortcut(keystroke) {
            self.copy_selection_or_visible(cx);
            return true;
        }
        if is_paste_shortcut(keystroke) {
            self.paste_clipboard(cx);
            return true;
        }

        let wrote = {
            let Some(tab) = self.active_tab_mut() else {
                return false;
            };
            let mods = keystroke.modifiers;
            if mods.shift
                && !mods.control
                && !mods.alt
                && !mods.platform
                && !tab.term.mode().contains(TermMode::ALT_SCREEN)
                && let Some(scroll) = match keystroke.key.as_str() {
                    "pageup" => Some(Scroll::PageUp),
                    "pagedown" => Some(Scroll::PageDown),
                    _ => None,
                }
            {
                tab.term.scroll_display(scroll);
                cx.notify();
                return true;
            }

            let app_cursor = tab.term.mode().contains(TermMode::APP_CURSOR);
            let Some(bytes) = encode_keystroke_with_mode(keystroke, app_cursor) else {
                return false;
            };
            tab.term.selection = None;
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(bytes)
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
        true
    }
}
