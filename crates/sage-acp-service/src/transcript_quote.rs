use serde::{Deserialize, Serialize};

use super::attached_context::{AttachedContexts, checked_on_read};
use sage_acp_protocol::contract::{ContractError, RequiredText, has_unsafe_display_character};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuoteKind {
    #[serde(rename = "transcriptQuote")]
    TranscriptQuote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, remote = "Self")]
pub struct TranscriptQuoteContext {
    pub kind: QuoteKind,
    pub ordinal: u8,
    pub source_turn_id: String,
    pub source_item_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub start_offset: u64,
    pub end_offset: u64,
}

impl TranscriptQuoteContext {
    fn check(&self) -> Result<(), &'static str> {
        let id = |id: &str| (1..=512).contains(&id.len()) && !id.chars().any(char::is_control);
        let text = |text: &str| {
            let unsafe_display =
                |ch| !matches!(ch, '\n' | '\t') && has_unsafe_display_character(ch);
            text.len() <= 4096 && !text.contains('\0') && !text.chars().any(unsafe_display)
        };
        let valid = (1..=8).contains(&self.ordinal)
            && id(&self.source_turn_id)
            && id(&self.source_item_id)
            && text(&self.text)
            && !self.text.trim().is_empty()
            && self.comment.as_deref().is_none_or(text)
            && self.start_offset < self.end_offset
            && self.end_offset <= 9_007_199_254_740_991;
        valid
            .then_some(())
            .ok_or("invalid bounded transcript quote")
    }
}

checked_on_read!(TranscriptQuoteContext);

pub(crate) use sage_acp_core::Prompt;
use sage_acp_core::PromptContext;

fn prompt_context(display: String, attached: &AttachedContexts) -> Box<PromptContext> {
    Box::new(PromptContext {
        retained: std::mem::size_of::<(String, AttachedContexts)>()
            + std::mem::size_of_val(attached.as_slice())
            + serde_json::to_vec(attached).map_or(0, |value| value.len()),
        attached: (!attached.as_slice().is_empty())
            .then(|| serde_json::to_value(attached).ok())
            .flatten(),
        display,
    })
}

pub(crate) fn with_preamble(prompt: Prompt, preamble: &str) -> Result<Prompt, ContractError> {
    let context = prompt.context.clone().unwrap_or_else(|| {
        prompt_context(prompt.as_str().to_owned(), &AttachedContexts::default())
    });
    let combined = format!("{preamble}\n\n{}", prompt.as_str());
    Ok(Prompt {
        text: RequiredText::new("prompt", combined)?,
        context: Some(context),
        ..prompt
    })
}
