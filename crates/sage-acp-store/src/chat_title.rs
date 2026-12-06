use sage_acp_core::session_title::is_chat_title_trim_character;
use sage_core::error::{AppError, AppResult};

pub mod auto_title;
pub mod title_source;

pub use auto_title::{auto_title_first_prompt_in, generated_title};
pub use title_source::{
    ChatTitleSource, SIDE_CHAT_ID_PREFIX, apply_harness_title_in, clear_harness_title_in,
    harness_title, placeholder_chat_title,
};

pub const MAX_CHAT_TITLE_BYTES: usize = 128;

pub const CHAT_TITLE_PREFIX: &str = "Chat: ";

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
