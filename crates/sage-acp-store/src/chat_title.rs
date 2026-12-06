pub mod auto_title;
pub mod title_source;

pub use auto_title::auto_title_first_prompt_in;
pub use sage_acp_core::chat_title::{
    CHAT_TITLE_PREFIX, ChatTitleSource, MAX_CHAT_TITLE_BYTES, SIDE_CHAT_ID_PREFIX,
    canonical_chat_title, chat_display_title, generated_title, harness_title,
    placeholder_chat_title,
};
pub use title_source::{apply_harness_title_in, clear_harness_title_in};
