use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{SESSION_TITLE_BYTES, SessionScopedEvent},
};

/// `None` when nothing printable is left: unreadable input is ignored, never taken as a clear.
pub(crate) fn harness_title_event(raw: &str) -> Option<SessionScopedEvent> {
    let title = title_line(raw, SESSION_TITLE_BYTES)?;
    RequiredText::new("sessionTitle", title)
        .ok()
        .map(|title| SessionScopedEvent::Title { title: Some(title) })
}

/// The chat falls back to the title Sage would have given it, unless the user named it or it is
/// a fork.
pub(crate) fn harness_title_cleared() -> SessionScopedEvent {
    SessionScopedEvent::Title { title: None }
}

pub(crate) fn is_chat_title_trim_character(value: char) -> bool {
    matches!(
        value,
        '\u{0009}'..='\u{000d}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn is_hidden_format_character(value: char) -> bool {
    matches!(
        value,
        '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
    )
}

pub(crate) fn is_line_break(value: char) -> bool {
    matches!(
        value,
        '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

pub(crate) fn title_line(text: &str, max_bytes: usize) -> Option<String> {
    let mut visible = String::new();
    for value in text.split(is_line_break).next()?.chars() {
        if value.is_control() && value.is_whitespace() {
            if !visible.ends_with(' ') {
                visible.push(' ');
            }
        } else if !value.is_control() && !is_hidden_format_character(value) {
            visible.push(value);
        }
    }
    let mut title = String::new();
    for character in visible.trim_matches(is_chat_title_trim_character).chars() {
        if title.len() + character.len_utf8() > max_bytes {
            break;
        }
        title.push(character);
    }
    let title = title.trim_end_matches(is_chat_title_trim_character);
    (!title.is_empty()).then(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(raw: &str) -> Option<String> {
        harness_title_event(raw).map(|event| match event {
            SessionScopedEvent::Title { title: Some(title) } => title.as_str().to_owned(),
            other => panic!("expected a title, got {other:?}"),
        })
    }

    #[test]
    fn keeps_the_first_printable_line_within_the_cap() {
        assert_eq!(title("  Fix login \nsecond"), Some("Fix login".into()));
        assert_eq!(title("Tab\there\u{1b}"), Some("Tab here".into()));
        assert_eq!(title("line one\rHow many"), Some("line one".into()));
        assert_eq!(title("line one\u{2028}second"), Some("line one".into()));
        assert_eq!(title("line one\u{85}second"), Some("line one".into()));
        assert_eq!(title("\u{7} \u{202e}Spoof"), Some("Spoof".into()));
        assert_eq!(title(""), None);
        assert_eq!(title(" \u{7} "), None);
        assert_eq!(title("\nlater line"), None);
        let long = title(&"é".repeat(SESSION_TITLE_BYTES)).unwrap();
        assert_eq!(long.len(), SESSION_TITLE_BYTES);
        assert!(long.chars().all(|value| value == 'é'));
    }
}
