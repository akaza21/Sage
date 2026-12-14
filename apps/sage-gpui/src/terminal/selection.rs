//! Terminal mouse selection (`T2`), SGR mouse & wheel forwarding (`T3`), and multi-line paste
//! detection (`T5`).

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use gpui::{Modifiers, MouseButton};

use super::events::TerminalEventListener;

/// Maps viewport-local pixel coordinates (already minus viewport padding) to an Alacritty grid
/// `(Point, Side)` accounting for scrollback `display_offset`.
pub fn pixel_to_grid_point(
    local_x: f32,
    local_y: f32,
    cols: usize,
    rows: usize,
    cell_w: f32,
    line_h: f32,
    display_offset: usize,
) -> (Point, Side) {
    let max_col = cols.saturating_sub(1);
    let max_row = rows.saturating_sub(1);
    let col_f = (local_x / cell_w.max(1.0)).max(0.0);
    let col = (col_f.floor() as usize).min(max_col);
    let frac = col_f - col_f.floor();
    let side = if frac >= 0.5 { Side::Right } else { Side::Left };
    let row = ((local_y / line_h.max(1.0)).floor().max(0.0) as usize).min(max_row);
    let line = Line(row as i32 - display_offset as i32);
    (Point::new(line, Column(col)), side)
}

/// Starts a single-click (char), double-click (word/semantic), or triple-click (line) selection.
pub fn start_selection(
    term: &mut Term<TerminalEventListener>,
    point: Point,
    side: Side,
    click_count: usize,
) {
    let kind = match click_count {
        0 | 1 => SelectionType::Simple,
        2 => SelectionType::Semantic,
        _ => SelectionType::Lines,
    };
    term.selection = Some(Selection::new(kind, point, side));
}

/// Extends an active selection during mouse drag.
pub fn update_selection(term: &mut Term<TerminalEventListener>, point: Point, side: Side) {
    if let Some(sel) = term.selection.as_mut() {
        sel.update(point, side);
    }
}

/// Selects all lines from the top of scrollback to the bottom-right visible cell.
pub fn select_all(term: &mut Term<TerminalEventListener>) {
    let grid = term.grid();
    let top = grid.topmost_line();
    let bottom = grid.bottommost_line();
    let last_col = Column(grid.columns().saturating_sub(1));
    let mut sel = Selection::new(SelectionType::Lines, Point::new(top, Column(0)), Side::Left);
    sel.update(Point::new(bottom, last_col), Side::Right);
    term.selection = Some(sel);
}

/// Returns the currently selected text when non-empty.
pub fn selected_text(term: &Term<TerminalEventListener>) -> Option<String> {
    term.selection_to_string().filter(|s| !s.is_empty())
}

/// True when the terminal has no selection or an empty single-point selection.
pub fn is_selection_empty(term: &Term<TerminalEventListener>) -> bool {
    term.selection.as_ref().is_none_or(|s| s.is_empty())
}

/// True when mouse events should be forwarded to the running terminal application instead of
/// driving local text selection (Shift bypasses mouse reporting by standard convention).
pub fn should_forward_mouse(mode: TermMode, shift_held: bool) -> bool {
    !shift_held && mode.intersects(TermMode::MOUSE_MODE)
}

/// Encodes a mouse event according to the active `TermMode` (`A2` / N1):
/// uses SGR (`1006`) only when `TermMode::SGR_MOUSE` is set; otherwise uses legacy X10 (`CSI M`)
/// when coordinates fit `1..=223` (returning `None` for out-of-range coords or when mouse mode is off).
pub fn encode_mouse_for_mode(
    mode: TermMode,
    button: u8,
    col_zero: usize,
    row_zero: usize,
    pressed: bool,
    mods: Modifiers,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        return Some(encode_sgr_mouse(button, col_zero, row_zero, pressed, mods));
    }
    if col_zero >= 223 || row_zero >= 223 {
        return None;
    }
    let mod_bits =
        (u8::from(mods.shift) << 2) | (u8::from(mods.alt) << 3) | (u8::from(mods.control) << 4);
    let cb = if pressed {
        button | mod_bits
    } else {
        3 | mod_bits
    };
    Some(vec![
        0x1b,
        b'[',
        b'M',
        cb.saturating_add(32),
        (col_zero as u8).saturating_add(33),
        (row_zero as u8).saturating_add(33),
    ])
}

/// Encodes a mouse button press/release or motion into SGR (`1006`) escape bytes (`T3`).
pub fn encode_sgr_mouse(
    button: u8,
    col_zero: usize,
    row_zero: usize,
    pressed: bool,
    mods: Modifiers,
) -> Vec<u8> {
    let mod_bits =
        (u8::from(mods.shift) << 2) | (u8::from(mods.alt) << 3) | (u8::from(mods.control) << 4);
    let cb = button | mod_bits;
    let cx = col_zero.saturating_add(1);
    let cy = row_zero.saturating_add(1);
    let suffix = if pressed { 'M' } else { 'm' };
    format!("\x1b[<{cb};{cx};{cy}{suffix}").into_bytes()
}

pub fn mouse_button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

/// Encodes a wheel scroll event for apps requesting mouse mode or alternate-screen scroll (`T3`).
/// Honors the Shift bypass (`A2`): when Shift is held, returns `None` to scroll locally.
pub fn encode_wheel_for_mode(
    mode: TermMode,
    scroll_up: bool,
    col_zero: usize,
    row_zero: usize,
    mods: Modifiers,
) -> Option<Vec<u8>> {
    if mods.shift {
        return None;
    }
    if mode.intersects(TermMode::MOUSE_MODE) {
        let code = if scroll_up { 64 } else { 65 };
        return encode_mouse_for_mode(mode, code, col_zero, row_zero, true, mods);
    }
    if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
        let app_cursor = mode.contains(TermMode::APP_CURSOR);
        let bytes = match (scroll_up, app_cursor) {
            (true, true) => b"\x1bOA".to_vec(),
            (true, false) => b"\x1b[A".to_vec(),
            (false, true) => b"\x1bOB".to_vec(),
            (false, false) => b"\x1b[B".to_vec(),
        };
        return Some(bytes);
    }
    None
}

/// Returns `true` when pasting `text` requires a multi-line confirmation prompt (`T5`):
/// bracketed paste is off and the clipboard contains a line break that would execute commands.
pub fn needs_multiline_paste_guard(text: &str, bracketed_paste: bool) -> bool {
    !bracketed_paste && (text.contains('\n') || text.contains('\r'))
}
