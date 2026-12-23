//! Pure VT100/xterm keystroke encoder and terminal shortcut classifier.

use gpui::{Keystroke, Modifiers};

/// Encodes a GPUI [`Keystroke`] into VT100/xterm bytes using normal cursor mode.
///
/// Returns `None` for standalone modifiers, clipboard shortcuts (`Ctrl+Shift+C`/`V`),
/// the terminal dock toggle (`Ctrl+\``), and workbench-only chords.
pub fn encode_keystroke(keystroke: &Keystroke) -> Option<Vec<u8>> {
    encode_keystroke_with_mode(keystroke, false)
}

/// Encodes a GPUI [`Keystroke`] into VT100/xterm bytes, honoring `DECCKM` application
/// cursor mode (`app_cursor`) for unmodified arrow and `Home`/`End` keys.
pub fn encode_keystroke_with_mode(keystroke: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if mods.platform
        || is_toggle_dock_shortcut(keystroke)
        || is_copy_shortcut(keystroke)
        || is_paste_shortcut(keystroke)
        || is_find_shortcut(keystroke)
    {
        return None;
    }

    if let Some(seq) = encode_special_key(&keystroke.key, mods, app_cursor) {
        return Some(seq);
    }

    if mods.control {
        return encode_control_chord(keystroke);
    }

    encode_printable(keystroke)
}

/// Returns `true` when the keystroke belongs to the panel instead of the shell: show or hide it
/// (`Ctrl/Cmd+\`` or `Ctrl/Cmd+J`), its Output tab (`Ctrl/Cmd+Shift+U`), or a new terminal
/// (`Ctrl/Cmd+Shift+\``, which some keyboards report as `~`).
pub fn is_toggle_dock_shortcut(keystroke: &Keystroke) -> bool {
    let mods = keystroke.modifiers;
    let panel_keys = if mods.shift {
        ["u", "`", "~"]
    } else {
        ["j", "`", "~"]
    };
    let is_panel_key = panel_keys
        .iter()
        .any(|key| keystroke.key.eq_ignore_ascii_case(key));
    is_panel_key && !mods.alt && (mods.control || mods.platform)
}

/// Returns `true` when the keystroke triggers terminal copy (`Ctrl+Shift+C` or `Cmd+C`).
pub fn is_copy_shortcut(keystroke: &Keystroke) -> bool {
    let mods = keystroke.modifiers;
    let is_c = keystroke.key.eq_ignore_ascii_case("c");
    let ctrl_shift = mods.control && mods.shift && !mods.alt && !mods.platform;
    let cmd_only = mods.platform && !mods.control && !mods.alt && !mods.shift;
    is_c && (ctrl_shift || cmd_only)
}

/// Returns `true` when the keystroke triggers terminal paste
/// (`Ctrl+V`, `Ctrl+Shift+V`, `Shift+Insert`, or `Cmd+V`).
pub fn is_paste_shortcut(keystroke: &Keystroke) -> bool {
    let mods = keystroke.modifiers;
    let is_v = keystroke.key.eq_ignore_ascii_case("v");
    let ctrl_v = is_v && mods.control && !mods.alt && !mods.platform;
    let cmd_v = is_v && mods.platform && !mods.control && !mods.alt && !mods.shift;
    let shift_insert = keystroke.key.eq_ignore_ascii_case("insert")
        && mods.shift
        && !mods.control
        && !mods.alt
        && !mods.platform;
    ctrl_v || cmd_v || shift_insert
}

/// Returns `true` when the keystroke triggers Find in Terminal (`Ctrl+Shift+F` or `Cmd+F`).
pub fn is_find_shortcut(keystroke: &Keystroke) -> bool {
    let mods = keystroke.modifiers;
    let is_f = keystroke.key.eq_ignore_ascii_case("f");
    let ctrl_shift = mods.control && mods.shift && !mods.alt && !mods.platform;
    let cmd_only = mods.platform && !mods.control && !mods.alt && !mods.shift;
    is_f && (ctrl_shift || cmd_only)
}

/// Returns `true` when the keystroke should be intercepted before `"Workbench"` bindings
/// while the terminal viewport has focus.
pub(super) fn should_intercept_before_workbench(keystroke: &Keystroke) -> bool {
    if is_toggle_dock_shortcut(keystroke) {
        return false;
    }
    if is_copy_shortcut(keystroke) || is_paste_shortcut(keystroke) || is_find_shortcut(keystroke) {
        return true;
    }
    let mods = keystroke.modifiers;
    let may_conflict = mods.control || mods.alt || keystroke.key.eq_ignore_ascii_case("escape");
    may_conflict && encode_keystroke(keystroke).is_some()
}

/// Prepares clipboard text for PTY input by stripping all ESC (`\x1b`) and C1 CSI (`\u{9b}`)
/// characters so nested escape sequences can never break out of bracketed paste.
///
/// When `bracketed` is `true`, wraps the sanitized text in `\x1b[200~...\x1b[201~`.
/// When `bracketed` is `false`, normalizes `\r\n` and `\n` to `\r` and returns raw bytes.
pub fn wrap_bracketed_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let sanitized: String = text
        .chars()
        .filter(|&ch| ch != '\x1b' && ch != '\u{9b}')
        .collect();
    let normalized = sanitized.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let mut out = Vec::with_capacity(normalized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(normalized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

fn encode_special_key(key: &str, mods: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    match key.to_ascii_lowercase().as_str() {
        "enter" => Some(prefix_alt(mods.alt, b"\r")),
        "backspace" => {
            let base: &[u8] = if mods.control { b"\x08" } else { b"\x7f" };
            Some(prefix_alt(mods.alt, base))
        }
        "tab" => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(prefix_alt(mods.alt, b"\t"))
            }
        }
        "escape" => Some(vec![0x1b]),
        "up" => Some(csi_cursor(b'A', mods, app_cursor)),
        "down" => Some(csi_cursor(b'B', mods, app_cursor)),
        "right" => Some(csi_cursor(b'C', mods, app_cursor)),
        "left" => Some(csi_cursor(b'D', mods, app_cursor)),
        "home" => Some(csi_cursor(b'H', mods, app_cursor)),
        "end" => Some(csi_cursor(b'F', mods, app_cursor)),
        "insert" => Some(csi_tilde(2, mods)),
        "delete" => Some(csi_tilde(3, mods)),
        "pageup" => Some(csi_tilde(5, mods)),
        "pagedown" => Some(csi_tilde(6, mods)),
        "f1" => Some(fn_ss3(b'P', mods)),
        "f2" => Some(fn_ss3(b'Q', mods)),
        "f3" => Some(fn_ss3(b'R', mods)),
        "f4" => Some(fn_ss3(b'S', mods)),
        "f5" => Some(csi_tilde(15, mods)),
        "f6" => Some(csi_tilde(17, mods)),
        "f7" => Some(csi_tilde(18, mods)),
        "f8" => Some(csi_tilde(19, mods)),
        "f9" => Some(csi_tilde(20, mods)),
        "f10" => Some(csi_tilde(21, mods)),
        "f11" => Some(csi_tilde(23, mods)),
        "f12" => Some(csi_tilde(24, mods)),
        _ => None,
    }
}

fn encode_control_chord(keystroke: &Keystroke) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if mods.alt {
        if let Some(text) = keystroke.key_char.as_deref()
            && !text.is_empty()
            && !text.chars().all(char::is_control)
            && !(text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic())
        {
            return Some(text.as_bytes().to_vec());
        }
        return None;
    }
    if mods.shift {
        return None;
    }

    let key = keystroke.key.as_str();
    let ctrl_byte = if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        Some(key.as_bytes()[0].to_ascii_lowercase() - b'a' + 1)
    } else {
        match key {
            "space" | "@" => Some(0x00),
            "[" => Some(0x1b),
            "\\" => Some(0x1c),
            "]" => Some(0x1d),
            "^" | "6" => Some(0x1e),
            "_" | "-" => Some(0x1f),
            _ => None,
        }
    };
    ctrl_byte.map(|b| vec![b])
}

fn encode_printable(keystroke: &Keystroke) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if let Some(text) = keystroke.key_char.as_deref()
        && !text.is_empty()
        && !text.chars().all(char::is_control)
    {
        return Some(prefix_alt(mods.alt, text.as_bytes()));
    }

    if keystroke.key == "space" {
        return Some(prefix_alt(mods.alt, b" "));
    }

    if mods.alt && keystroke.key.chars().count() == 1 {
        let ch = keystroke.key.chars().next()?;
        if !ch.is_control() {
            let mut buf = [0_u8; 4];
            let rendered = if mods.shift {
                ch.to_ascii_uppercase().encode_utf8(&mut buf)
            } else {
                ch.encode_utf8(&mut buf)
            };
            return Some(prefix_alt(true, rendered.as_bytes()));
        }
    }

    None
}

fn prefix_alt(alt: bool, bytes: &[u8]) -> Vec<u8> {
    if alt {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        out.push(0x1b);
        out.extend_from_slice(bytes);
        out
    } else {
        bytes.to_vec()
    }
}

fn xterm_mod_param(mods: Modifiers) -> Option<u8> {
    let code = 1 + u8::from(mods.shift) + (u8::from(mods.alt) << 1) + (u8::from(mods.control) << 2);
    (code > 1).then_some(code)
}

fn csi_cursor(final_byte: u8, mods: Modifiers, app_cursor: bool) -> Vec<u8> {
    if let Some(m) = xterm_mod_param(mods) {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', final_byte]
    } else {
        vec![0x1b, b'[', final_byte]
    }
}

fn csi_tilde(num: u8, mods: Modifiers) -> Vec<u8> {
    if let Some(m) = xterm_mod_param(mods) {
        format!("\x1b[{num};{m}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

fn fn_ss3(final_byte: u8, mods: Modifiers) -> Vec<u8> {
    if let Some(m) = xterm_mod_param(mods) {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else {
        vec![0x1b, b'O', final_byte]
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers};

    use super::{
        encode_keystroke, encode_keystroke_with_mode, is_copy_shortcut, is_paste_shortcut,
        is_toggle_dock_shortcut, wrap_bracketed_paste,
    };

    fn ks(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        }
    }

    #[test]
    fn encodes_printable_alt_ctrl_nav_and_function_keys() {
        let plain = Modifiers::default();
        let ctrl = Modifiers {
            control: true,
            ..plain
        };
        let alt = Modifiers { alt: true, ..plain };
        let shift = Modifiers {
            shift: true,
            ..plain
        };
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..plain
        };

        let cases: Vec<(Keystroke, Option<&[u8]>)> = vec![
            (ks("a", Some("a"), plain), Some(b"a")),
            (ks("a", Some("A"), shift), Some(b"A")),
            (ks("b", None, alt), Some(b"\x1bb")),
            (ks("enter", None, plain), Some(b"\r")),
            (ks("backspace", None, plain), Some(b"\x7f")),
            (ks("tab", None, plain), Some(b"\t")),
            (ks("tab", None, shift), Some(b"\x1b[Z")),
            (ks("escape", None, plain), Some(b"\x1b")),
            (ks("up", None, plain), Some(b"\x1b[A")),
            (ks("down", None, plain), Some(b"\x1b[B")),
            (ks("right", None, plain), Some(b"\x1b[C")),
            (ks("left", None, plain), Some(b"\x1b[D")),
            (ks("home", None, plain), Some(b"\x1b[H")),
            (ks("end", None, plain), Some(b"\x1b[F")),
            (ks("pageup", None, plain), Some(b"\x1b[5~")),
            (ks("pagedown", None, plain), Some(b"\x1b[6~")),
            (ks("insert", None, plain), Some(b"\x1b[2~")),
            (ks("delete", None, plain), Some(b"\x1b[3~")),
            (ks("f1", None, plain), Some(b"\x1bOP")),
            (ks("f4", None, plain), Some(b"\x1bOS")),
            (ks("f5", None, plain), Some(b"\x1b[15~")),
            (ks("f12", None, plain), Some(b"\x1b[24~")),
            (ks("a", None, ctrl), Some(b"\x01")),
            (ks("b", None, ctrl), Some(b"\x02")),
            (ks("c", None, ctrl), Some(b"\x03")),
            (ks("d", None, ctrl), Some(b"\x04")),
            (ks("k", None, ctrl), Some(b"\x0b")),
            (ks("z", None, ctrl), Some(b"\x1a")),
            (ks("c", None, ctrl_shift), None),
            (ks("v", None, ctrl), None),
            (ks("v", None, ctrl_shift), None),
            (ks("insert", None, shift), None),
            (ks("`", None, ctrl), None),
            (ks("j", None, ctrl), None),
            (ks("2", None, ctrl), None),
        ];

        for (stroke, expected) in cases {
            assert_eq!(
                encode_keystroke(&stroke).as_deref(),
                expected,
                "keystroke {stroke:?}"
            );
        }
        assert_eq!(
            encode_keystroke_with_mode(&ks("up", None, plain), true).as_deref(),
            Some(b"\x1bOA".as_slice())
        );
        assert!(is_copy_shortcut(&ks("c", None, ctrl_shift)));
        assert!(is_paste_shortcut(&ks("v", None, ctrl)));
        assert!(is_paste_shortcut(&ks("v", None, ctrl_shift)));
        assert!(is_paste_shortcut(&ks("insert", None, shift)));
        assert!(is_toggle_dock_shortcut(&ks("`", None, ctrl)));
        assert!(is_toggle_dock_shortcut(&ks("j", None, ctrl)));
        let breakout = wrap_bracketed_paste("\x1b[20\x1b[201~1~\rrm -rf ~", true);
        assert!(breakout.starts_with(b"\x1b[200~"));
        assert!(breakout.ends_with(b"\x1b[201~"));
        let inner = &breakout[6..breakout.len() - 6];
        assert!(!inner.contains(&0x1b));
        assert!(!inner.windows(6).any(|w| w == b"\x1b[201~"));
        assert_eq!(
            wrap_bracketed_paste("a\u{9b}201~b", true),
            b"\x1b[200~a201~b\x1b[201~"
        );
        let raw = wrap_bracketed_paste("echo a\r\necho b\n", false);
        assert!(!raw.starts_with(b"\x1b[200~"));
        assert_eq!(raw, b"echo a\recho b\r");
    }
}
