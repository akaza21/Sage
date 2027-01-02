use gpui::{Keystroke, Modifiers};

pub fn encode_keystroke_with_mode(keystroke: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    if keystroke.modifiers.platform || is_terminal_shortcut(keystroke) {
        None
    } else if let Some(bytes) = encode_special_key(keystroke, app_cursor) {
        Some(bytes)
    } else if keystroke.modifiers.control {
        encode_control_chord(keystroke)
    } else {
        encode_printable(keystroke)
    }
}

fn holds(mods: Modifiers, wanted: Modifiers) -> bool {
    let function = mods.function;
    mods == Modifiers { function, ..wanted }
}

pub(super) fn is_only_shift(mods: Modifiers) -> bool {
    holds(mods, Modifiers::shift())
}

fn is_letter_shortcut(keystroke: &Keystroke, letter: &str) -> bool {
    let mods = keystroke.modifiers;
    keystroke.key.eq_ignore_ascii_case(letter)
        && (holds(mods, Modifiers::control_shift()) || holds(mods, Modifiers::command()))
}

pub fn is_copy_shortcut(keystroke: &Keystroke) -> bool {
    is_letter_shortcut(keystroke, "c")
}

pub fn is_paste_shortcut(keystroke: &Keystroke) -> bool {
    let (key, mods) = (&keystroke.key, keystroke.modifiers);
    is_letter_shortcut(keystroke, "v")
        || (key.eq_ignore_ascii_case("v") && holds(mods, Modifiers::control()))
        || (key.eq_ignore_ascii_case("insert") && is_only_shift(mods))
}

pub fn is_find_shortcut(keystroke: &Keystroke) -> bool {
    is_letter_shortcut(keystroke, "f")
}

fn is_terminal_shortcut(keystroke: &Keystroke) -> bool {
    is_copy_shortcut(keystroke) || is_paste_shortcut(keystroke) || is_find_shortcut(keystroke)
}

pub(super) fn should_intercept_before_workbench(keystroke: &Keystroke) -> bool {
    let mods = keystroke.modifiers;
    let may_conflict = mods.control || mods.alt || keystroke.key.eq_ignore_ascii_case("escape");
    is_terminal_shortcut(keystroke)
        || (may_conflict && encode_keystroke_with_mode(keystroke, false).is_some())
}

pub(super) fn line_breaks_as_enter(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

pub fn wrap_bracketed_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = line_breaks_as_enter(&text.replace(['\x1b', '\u{9b}'], ""));
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

fn encode_special_key(keystroke: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    let held = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.control);
    let letter = |letter: char, app_mode: bool| match (held, app_mode) {
        (1, true) => format!("\x1bO{letter}"),
        (1, false) => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{held}{letter}"),
    };
    let number = |number: u8| match held {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{held}~"),
    };
    let text = match keystroke.key.to_ascii_lowercase().as_str() {
        "enter" => return Some(with_alt(mods, "\r")),
        "backspace" => return Some(with_alt(mods, if mods.control { "\x08" } else { "\x7f" })),
        "tab" if mods.shift => "\x1b[Z".to_owned(),
        "tab" => return Some(with_alt(mods, "\t")),
        "escape" => "\x1b".to_owned(),
        "up" => letter('A', app_cursor),
        "down" => letter('B', app_cursor),
        "right" => letter('C', app_cursor),
        "left" => letter('D', app_cursor),
        "home" => letter('H', app_cursor),
        "end" => letter('F', app_cursor),
        "f1" => letter('P', true),
        "f2" => letter('Q', true),
        "f3" => letter('R', true),
        "f4" => letter('S', true),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        "f5" => number(15),
        "f6" => number(17),
        "f7" => number(18),
        "f8" => number(19),
        "f9" => number(20),
        "f10" => number(21),
        "f11" => number(23),
        "f12" => number(24),
        _ => return None,
    };
    Some(text.into_bytes())
}

fn typed_text(keystroke: &Keystroke) -> Option<&str> {
    let text = keystroke.key_char.as_deref()?;
    (!text.chars().all(char::is_control)).then_some(text)
}

fn encode_control_chord(keystroke: &Keystroke) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if mods.alt {
        let is_letter = |text: &str| text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic();
        let text = typed_text(keystroke).filter(|text| !is_letter(text))?;
        return Some(text.as_bytes().to_vec());
    }
    let byte = match keystroke.key.as_str() {
        "_" | "-" | "/" => 0x1f,
        _ if mods.shift => return None,
        "space" | "@" => 0x00,
        "[" => 0x1b,
        "\\" => 0x1c,
        "]" => 0x1d,
        "^" | "6" => 0x1e,
        key => match key.as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => letter.to_ascii_lowercase() - b'a' + 1,
            _ => return None,
        },
    };
    Some(vec![byte])
}

fn encode_printable(keystroke: &Keystroke) -> Option<Vec<u8>> {
    let mods = keystroke.modifiers;
    if let Some(text) = typed_text(keystroke) {
        return Some(with_alt(mods, text));
    }
    let key = keystroke.key.as_str();
    if key == "space" {
        return Some(with_alt(mods, " "));
    }
    let mut chars = key.chars();
    let is_one = chars.next().is_some_and(|ch| !ch.is_control()) && chars.next().is_none();
    (mods.alt && is_one).then(|| {
        if mods.shift {
            with_alt(mods, &key.to_ascii_uppercase())
        } else {
            with_alt(mods, key)
        }
    })
}

fn with_alt(mods: Modifiers, text: &str) -> Vec<u8> {
    let escape = if mods.alt { "\x1b" } else { "" };
    format!("{escape}{text}").into_bytes()
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers};

    use super::{
        encode_keystroke_with_mode, is_copy_shortcut, is_paste_shortcut, wrap_bracketed_paste,
    };

    fn ks(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        }
    }

    #[test]
    fn a_program_gets_each_key_except_the_ones_for_copy_and_paste() {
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
            (ks("b", None, alt), Some(b"\x1bb")),
            (ks("enter", None, plain), Some(b"\r")),
            (ks("backspace", None, plain), Some(b"\x7f")),
            (ks("tab", None, plain), Some(b"\t")),
            (ks("tab", None, shift), Some(b"\x1b[Z")),
            (ks("escape", None, plain), Some(b"\x1b")),
            (ks("up", None, plain), Some(b"\x1b[A")),
            (ks("home", None, plain), Some(b"\x1b[H")),
            (ks("pageup", None, plain), Some(b"\x1b[5~")),
            (ks("delete", None, plain), Some(b"\x1b[3~")),
            (ks("f1", None, plain), Some(b"\x1bOP")),
            (ks("f12", None, plain), Some(b"\x1b[24~")),
            (ks("c", None, ctrl), Some(b"\x03")),
            (ks("z", None, ctrl), Some(b"\x1a")),
            (ks("c", None, ctrl_shift), None),
            (ks("v", None, ctrl), None),
            (ks("v", None, ctrl_shift), None),
            (ks("insert", None, shift), None),
            (ks("j", None, ctrl), Some(b"\n")),
            (ks("/", None, ctrl), Some(b"\x1f")),
            (ks("-", None, ctrl_shift), Some(b"\x1f")),
            (ks("2", None, ctrl), None),
        ];

        for (stroke, expected) in cases {
            assert_eq!(
                encode_keystroke_with_mode(&stroke, false).as_deref(),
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
    }

    #[test]
    fn pasted_text_cannot_leave_the_paste_and_run() {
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
