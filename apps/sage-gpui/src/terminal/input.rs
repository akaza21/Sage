//! Mouse selection (`T2`), SGR mouse & wheel forwarding (`T3`), copy/select-all, and
//! multi-line paste guard (`T5`) handlers for `TerminalDock`.

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::{Point as GridPoint, Side};
use alacritty_terminal::term::TermMode;
use gpui::{
    ClipboardItem, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, Window, px,
};

use super::TerminalDock;
use super::links::{activate_terminal_link, detect_link_at_cell};
use super::render::{VIEWPORT_PAD_X, VIEWPORT_PAD_Y};
use super::selection::{
    encode_mouse_for_mode, encode_wheel_for_mode, is_selection_empty, mouse_button_code,
    pixel_to_grid_point, select_all, selected_text, should_forward_mouse, start_selection,
    update_selection,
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
            && let Some((target, cwd)) = self
                .active_tab()
                .and_then(|tab| detect_link_at_cell(&tab.term, pt).map(|t| (t, tab.cwd.clone())))
        {
            activate_terminal_link(&self.state, target, cwd.as_deref(), cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if forward {
            self.selecting = false;
            let mode = self.active_tab().map(|t| *t.term.mode());
            if let (Some(mode), Some(code)) = (mode, mouse_button_code(MouseButton::Left))
                && let Some(bytes) =
                    encode_mouse_for_mode(mode, code, col, row, true, event.modifiers)
            {
                self.write_active_bytes(bytes, cx);
            }
        } else if let Some(tab) = self.active_tab_mut() {
            start_selection(&mut tab.term, pt, side, event.click_count);
            self.selecting = true;
        }
        cx.notify();
    }

    fn drag_autoscroll_delta(&self, pos: Point<Pixels>) -> i32 {
        let (_, raw_y) = self.viewport_local_point(pos);
        let vp_h = f32::from(self.viewport_geom.get().size.height);
        if raw_y < VIEWPORT_PAD_Y {
            1
        } else if vp_h > VIEWPORT_PAD_Y * 2.0 && raw_y > vp_h - VIEWPORT_PAD_Y {
            -1
        } else {
            0
        }
    }

    fn start_autoscroll_loop(&mut self, cx: &mut Context<Self>) {
        if self.autoscroll_task.is_some() {
            return;
        }
        self.autoscroll_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                let keep = weak
                    .update(cx, |this, cx| {
                        let Some(pos) = this.drag_select_pos.filter(|_| this.selecting) else {
                            this.autoscroll_task = None;
                            return false;
                        };
                        let delta = this.drag_autoscroll_delta(pos);
                        if delta == 0 {
                            this.autoscroll_task = None;
                            return false;
                        }
                        if let Some(tab) = this.active_tab_mut() {
                            tab.term.scroll_display(Scroll::Delta(delta));
                        }
                        if let Some((pt, side, _, _)) = this.grid_coords_for_position(pos)
                            && let Some(tab) = this.active_tab_mut()
                        {
                            update_selection(&mut tab.term, pt, side);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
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
                self.drag_select_pos = None;
                self.autoscroll_task = None;
                return;
            }
            self.drag_select_pos = Some(event.position);
            let auto_scroll = self.drag_autoscroll_delta(event.position);
            if auto_scroll != 0 {
                if let Some(tab) = self.active_tab_mut() {
                    tab.term.scroll_display(Scroll::Delta(auto_scroll));
                }
                self.start_autoscroll_loop(cx);
            } else {
                self.autoscroll_task = None;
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
        let Some(mode) = self.active_tab().map(|tab| *tab.term.mode()) else {
            return;
        };
        let report = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && event.pressed_button.is_some());
        if !report {
            return;
        }
        if let Some((_, _, col, row)) = self.grid_coords_for_position(event.position) {
            let btn = event
                .pressed_button
                .and_then(mouse_button_code)
                .unwrap_or(3);
            if let Some(bytes) =
                encode_mouse_for_mode(mode, btn | 32, col, row, true, event.modifiers)
            {
                self.write_active_bytes(bytes, cx);
            }
        }
    }

    pub(super) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_mouse_release(event.button, event.position, event.modifiers, cx);
    }

    pub(super) fn on_mouse_up_out(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_mouse_release(event.button, event.position, event.modifiers, cx);
    }

    fn finish_mouse_release(
        &mut self,
        button: MouseButton,
        pos: Point<Pixels>,
        mods: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        if button == MouseButton::Left && self.selecting {
            self.selecting = false;
            self.drag_select_pos = None;
            self.autoscroll_task = None;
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
            .is_some_and(|tab| should_forward_mouse(*tab.term.mode(), mods.shift));
        if forward {
            self.forward_mouse_button(button, pos, false, mods, cx);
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
        let Some(mode) = self.active_tab().map(|tab| *tab.term.mode()) else {
            return;
        };
        if let Some((_, _, col, row)) = self.grid_coords_for_position(pos)
            && let Some(bytes) = encode_mouse_for_mode(mode, code, col, row, pressed, mods)
        {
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

    /// Copies only the active terminal selection; does nothing when nothing is selected (`A8` / N8).
    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.active_tab().and_then(|tab| selected_text(&tab.term)) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn select_all_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            select_all(&mut tab.term);
            cx.notify();
        }
    }
}
