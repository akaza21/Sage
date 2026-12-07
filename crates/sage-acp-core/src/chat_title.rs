pub(crate) mod generated;
pub(crate) mod preferences;
pub(crate) mod prompt;

use crate::session_title::{is_chat_title_trim_character, title_line};
use sage_core::error::{AppError, AppResult};

pub use generated::generated_title;
pub use preferences::{TitlePreferences, TitleSettings};
pub use prompt::prompt_title;

pub const MAX_CHAT_TITLE_BYTES: usize = 128;
pub const CHAT_TITLE_PREFIX: &str = "Chat: ";
pub const SIDE_CHAT_ID_PREFIX: &str = "side-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleCapability {
    Receive,
    ReadExisting,
    GenerateIsolated,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTitleSource {
    Default,
    Prompt,
    Harness,
    User,
    Fork,
}

impl ChatTitleSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Prompt => "prompt",
            Self::Harness => "harness",
            Self::User => "user",
            Self::Fork => "fork",
        }
    }
}

pub fn chat_display_title(stored: &str) -> &str {
    stored.strip_prefix(CHAT_TITLE_PREFIX).unwrap_or(stored)
}

pub fn canonical_chat_title(input: &str) -> AppResult<String> {
    let title = input.trim_matches(is_chat_title_trim_character);
    if title.is_empty() {
        return Err(AppError::InvalidRequest(
            "Chat title must not be empty after trimming".into(),
        ));
    }
    if title.len() > MAX_CHAT_TITLE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "Chat title may contain at most {MAX_CHAT_TITLE_BYTES} UTF-8 bytes"
        )));
    }
    if title.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(
            "Chat title must not contain control characters".into(),
        ));
    }
    Ok(format!("{CHAT_TITLE_PREFIX}{title}"))
}

pub fn placeholder_chat_title(chat_id: &str) -> &'static str {
    if chat_id.starts_with(SIDE_CHAT_ID_PREFIX) {
        "Chat: Side chat"
    } else {
        "Chat: Chat"
    }
}

pub(crate) fn is_placeholder(display: &str) -> bool {
    [
        "new chat",
        "untitled",
        "new session",
        "untitled chat",
        "untitled session",
        "chat",
        "new conversation",
    ]
    .iter()
    .any(|placeholder| {
        display
            .trim_end_matches(['.', '!', '?', '…'])
            .eq_ignore_ascii_case(placeholder)
    })
}

pub(crate) fn first_line_title(text: &str) -> Option<String> {
    canonical_chat_title(&title_line(text, MAX_CHAT_TITLE_BYTES)?).ok()
}

pub fn harness_title(raw: &str) -> Option<String> {
    let title = first_line_title(raw)?;
    let display = chat_display_title(&title)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!is_placeholder(&display)).then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_is_utf8_bounded_and_does_not_use_later_lines() {
        assert_eq!(
            first_line_title("  Fix the sidebar\nIgnore this  "),
            Some("Chat: Fix the sidebar".into())
        );
        let title = first_line_title(&"🙂".repeat(100)).unwrap();
        assert_eq!(title.strip_prefix("Chat: ").unwrap().len(), 128);
        assert_eq!(first_line_title("\nsecond line"), None);
        assert_eq!(first_line_title("\u{feff}"), None);
        assert_eq!(
            first_line_title("\u{feff}Fix sidebar\u{feff}"),
            Some("Chat: Fix sidebar".into())
        );
        assert_eq!(
            first_line_title("hello\tworld"),
            Some("Chat: hello world".into())
        );
        assert_eq!(
            first_line_title("hello \t\tworld"),
            Some("Chat: hello world".into())
        );
        assert_eq!(
            first_line_title("line one\rHow many lines"),
            Some("Chat: line one".into())
        );
    }
}
