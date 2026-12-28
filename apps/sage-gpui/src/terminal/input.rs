use std::time::Duration;

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use gpui::{
    ClipboardItem, Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollDelta, ScrollEvent, Window, px,
};

use super::cells::{VIEWPORT_PAD_X, VIEWPORT_PAD_Y};
use super::links::{activate_terminal_link, detect_link_at_cell};
use super::selection::{encode_mouse_for_mode, encode_wheel_for_mode, mouse_button_code};
use super::{TerminalDock, ViewportGeometry};

const AUTOSCROLL_PAUSE: Duration = Duration::from_millis(50);
const NO_BUTTON: u8 = 3;
const WHILE_MOVING: u8 = 32;

struct CellUnderMouse {
    point: GridPoint,
    side: Side,
    row: usize,
}

impl TerminalDock {
    fn mode(&self) -> TermMode {
        self.active_tab()
            .map_or(TermMode::NONE, |tab| *tab.term.mode())
    }

    fn program_takes_mouse(&self, mods: Modifiers) -> bool {
        !mods.shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn cell_at(&self, position: Point<Pixels>) -> Option<CellUnderMouse> {
        let grid = self.active_tab()?.term.grid();
        let ViewportGeometry { bounds, cell } = self.viewport_geom.get();
        let local = position - bounds.origin;
        let x = (f32::from(local.x) - VIEWPORT_PAD_X).max(0.0) / cell.width;
        let y = (f32::from(local.y) - VIEWPORT_PAD_Y).max(0.0) / cell.height;
        let col = (x as usize).min(grid.columns().saturating_sub(1));
        let row = (y as usize).min(grid.screen_lines().saturating_sub(1));
        let line = Line(row as i32 - grid.display_offset() as i32);
        Some(CellUnderMouse {
            point: GridPoint::new(line, Column(col)),
            side: if x.fract() >= 0.5 {
                Side::Right
            } else {
                Side::Left
            },
            row,
        })
    }

    fn report_mouse(
        &mut self,
        button: Option<u8>,
        position: Point<Pixels>,
        pressed: bool,
        mods: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if let (Some(button), Some(cell)) = (button, self.cell_at(position))
            && let Some(bytes) = encode_mouse_for_mode(
                self.mode(),
                button,
                cell.point.column.0,
                cell.row,
                pressed,
                mods,
            )
        {
            self.write_to_program(bytes, cx);
        }
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (button, position, mods) = (event.button, event.position, event.modifiers);
        self.header_menu = None;
        self.context_menu_pos = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();

        if self.program_takes_mouse(mods) {
            self.selecting &= button != MouseButton::Left;
            return self.report_mouse(mouse_button_code(button), position, true, mods, cx);
        }
        if button == MouseButton::Right {
            self.context_menu_pos = Some(position);
            return cx.stop_propagation();
        }
        let Some(cell) = self
            .cell_at(position)
            .filter(|_| button == MouseButton::Left)
        else {
            return;
        };
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if (mods.control || mods.platform)
            && let Some(target) = detect_link_at_cell(&tab.term, cell.point)
        {
            let folder = tab.cwd.clone();
            activate_terminal_link(&self.state, target, folder.as_ref(), cx);
            return cx.stop_propagation();
        }
        let kind = match event.click_count {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        tab.term.selection = Some(Selection::new(kind, cell.point, cell.side));
        self.selecting = true;
    }

    fn autoscroll_lines(&self, position: Point<Pixels>) -> i32 {
        let ViewportGeometry { bounds, .. } = self.viewport_geom.get();
        let pad = px(VIEWPORT_PAD_Y);
        if position.y < bounds.top() + pad {
            1
        } else if bounds.size.height > pad * 2.0 && position.y > bounds.bottom() - pad {
            -1
        } else {
            0
        }
    }

    fn drag_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(position) = self.drag_select_pos.filter(|_| self.selecting) else {
            return false;
        };
        let lines = self.autoscroll_lines(position);
        if lines != 0
            && let Some(tab) = self.active_tab_mut()
        {
            tab.term.scroll_display(Scroll::Delta(lines));
        }
        if let Some(cell) = self.cell_at(position)
            && let Some(selection) = self
                .active_tab_mut()
                .and_then(|tab| tab.term.selection.as_mut())
        {
            selection.update(cell.point, cell.side);
        }
        cx.notify();
        lines != 0
    }

    fn keep_scrolling(&mut self, cx: &mut Context<Self>) {
        self.autoscroll_task = Some(cx.spawn(async move |dock, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_PAUSE).await;
                let scrolls = dock.update(cx, |dock, cx| dock.drag_selection(cx));
                if !scrolls.unwrap_or(false) {
                    break;
                }
            }
            dock.update(cx, |dock, _| dock.autoscroll_task = None).ok();
        }));
    }

    pub(super) fn stop_selecting(&mut self) {
        self.selecting = false;
        self.drag_select_pos = None;
        self.autoscroll_task = None;
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = event.pressed_button;
        if self.selecting {
            if pressed != Some(MouseButton::Left) {
                return self.stop_selecting();
            }
            self.drag_select_pos = Some(event.position);
            if !self.drag_selection(cx) {
                self.autoscroll_task = None;
            } else if self.autoscroll_task.is_none() {
                self.keep_scrolling(cx);
            }
            return;
        }
        let mode = self.mode();
        let is_wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && pressed.is_some());
        if is_wanted && !event.modifiers.shift {
            let button = pressed.and_then(mouse_button_code).unwrap_or(NO_BUTTON);
            let button = Some(button | WHILE_MOVING);
            self.report_mouse(button, event.position, true, event.modifiers, cx);
        }
    }

    pub(super) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && self.selecting {
            self.stop_selecting();
            if let Some(tab) = self.active_tab_mut() {
                let selection = tab.term.selection.take();
                tab.term.selection = selection.filter(|selection| !selection.is_empty());
            }
            cx.notify();
        } else if self.program_takes_mouse(event.modifiers) {
            let button = mouse_button_code(event.button);
            self.report_mouse(button, event.position, false, event.modifiers, cx);
        }
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_height = self.viewport_geom.get().cell.height;
        let lines = match event.delta {
            ScrollDelta::Lines(by) => by.y,
            ScrollDelta::Pixels(by) => f32::from(by.y) / line_height,
        };
        self.scroll_rest += lines;
        let lines = self.scroll_rest.trunc() as i32;
        self.scroll_rest = self.scroll_rest.fract();
        if lines == 0 {
            return;
        }
        let cell = self.cell_at(event.position);
        let (col, row) = cell.map_or((0, 0), |cell| (cell.point.column.0, cell.row));
        let step = encode_wheel_for_mode(self.mode(), lines > 0, col, row, event.modifiers);
        if let Some(step) = step {
            self.write_to_program(step.repeat(lines.unsigned_abs().min(5) as usize), cx);
        } else if let Some(tab) = self.active_tab_mut() {
            tab.term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        let text = self
            .active_tab()
            .and_then(|tab| tab.term.selection_to_string());
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn select_all_active(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let grid = tab.term.grid();
        let top = GridPoint::new(grid.topmost_line(), Column(0));
        let bottom = GridPoint::new(grid.bottommost_line(), grid.last_column());
        let mut selection = Selection::new(SelectionType::Lines, top, Side::Left);
        selection.update(bottom, Side::Right);
        tab.term.selection = Some(selection);
        cx.notify();
    }
}
