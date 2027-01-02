use alacritty_terminal::term::TermMode;
use gpui::{Modifiers, MouseButton};

const LAST_LEGACY_CELL: usize = 222;

pub fn encode_mouse_for_mode(
    mode: TermMode,
    button: u8,
    col: usize,
    row: usize,
    pressed: bool,
    mods: Modifiers,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let held =
        (u8::from(mods.shift) << 2) | (u8::from(mods.alt) << 3) | (u8::from(mods.control) << 4);
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if pressed { 'M' } else { 'm' };
        let (button, col, row) = (button | held, col + 1, row + 1);
        return Some(format!("\x1b[<{button};{col};{row}{suffix}").into_bytes());
    }
    if col.max(row) > LAST_LEGACY_CELL {
        return None;
    }
    let button = if pressed { button } else { 3 } | held;
    let place = |cell: usize| cell as u8 + 33;
    Some(vec![0x1b, b'[', b'M', button + 32, place(col), place(row)])
}

pub(super) fn mouse_button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

pub fn encode_wheel_for_mode(
    mode: TermMode,
    scroll_up: bool,
    col: usize,
    row: usize,
    mods: Modifiers,
) -> Option<Vec<u8>> {
    if mods.shift {
        return None;
    }
    if mode.intersects(TermMode::MOUSE_MODE) {
        let button = if scroll_up { 64 } else { 65 };
        return encode_mouse_for_mode(mode, button, col, row, true, mods);
    }
    let prefix = match mode.contains(TermMode::APP_CURSOR) {
        true => 'O',
        false => '[',
    };
    let key = if scroll_up { 'A' } else { 'B' };
    mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        .then(|| format!("\x1b{prefix}{key}").into_bytes())
}

pub fn needs_multiline_paste_guard(text: &str, bracketed_paste: bool) -> bool {
    !bracketed_paste && text.contains(['\n', '\r'])
}
