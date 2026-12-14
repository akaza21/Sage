use serde::{Deserialize, Deserializer, Serialize, de};

use super::attached_context::AttachedContexts;
use sage_acp_protocol::contract::{ContractError, RequiredText, has_unsafe_display_character};

pub(crate) fn assistant_text(payload_json: &str) -> Option<String> {
    use sage_acp_protocol::intent::NormalizedPayload;
    use sage_acp_store::TextRole;
    match sage_acp_store::decode_payload(payload_json).ok()? {
        (NormalizedPayload::Text { text, .. }, None | Some(TextRole::Assistant)) => {
            Some(text.as_str().to_owned())
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuoteSourceMismatch;

impl From<QuoteSourceMismatch> for super::ipc::AcpIpcError {
    fn from(_: QuoteSourceMismatch) -> Self {
        Self::InvalidRequest {
            message: sage_acp_protocol::contract::SafeText::new(
                "message",
                "An annotation no longer matches its source answer.",
            )
            .expect("static ACP message is bounded"),
        }
    }
}

pub fn validate_quote_sources<E>(
    contexts: &AttachedContexts,
    mut source_payload: impl FnMut(&str, &str) -> Result<Option<String>, E>,
) -> Result<(), QuoteSourceMismatch> {
    contexts
        .as_slice()
        .iter()
        .try_for_each(|context| match context {
            super::attached_context::AttachedContext::TranscriptQuote(quote) => {
                let payload = source_payload(&quote.source_turn_id, &quote.source_item_id)
                    .map_err(|_| QuoteSourceMismatch)?;
                validate_quote_payload(payload.as_deref(), quote)
            }
            _ => Ok(()),
        })
}

pub(crate) fn validate_quote_payload(
    payload: Option<&str>,
    quote: &TranscriptQuoteContext,
) -> Result<(), QuoteSourceMismatch> {
    let text = payload
        .and_then(assistant_text)
        .ok_or(QuoteSourceMismatch)?;
    let length = text.encode_utf16().count() as u64;
    if quote.end_offset > length {
        return Err(QuoteSourceMismatch);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuoteKind {
    #[serde(rename = "transcriptQuote")]
    TranscriptQuote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptQuoteContext {
    pub kind: QuoteKind,
    pub ordinal: u8,
    pub source_turn_id: String,
    pub source_item_id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub start_offset: u64,
    pub end_offset: u64,
}

impl<'de> Deserialize<'de> for TranscriptQuoteContext {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            kind: QuoteKind,
            ordinal: u8,
            source_turn_id: String,
            source_item_id: String,
            text: String,
            comment: Option<String>,
            start_offset: u64,
            end_offset: u64,
        }
        let value = Wire::deserialize(deserializer)?;
        let unsafe_display = |text: &str| {
            text.chars()
                .any(|ch| ch != '\n' && ch != '\t' && has_unsafe_display_character(ch))
        };
        if !(1..=8).contains(&value.ordinal)
            || unsafe_display(&value.text)
            || value.comment.as_deref().is_some_and(unsafe_display)
            || [&value.source_turn_id, &value.source_item_id]
                .iter()
                .any(|id| id.is_empty() || id.len() > 512 || id.chars().any(char::is_control))
            || value.text.trim().is_empty()
            || value.text.len() > 4096
            || value.text.contains('\0')
            || value
                .comment
                .as_ref()
                .is_some_and(|text| text.len() > 4096 || text.contains('\0'))
            || value.end_offset <= value.start_offset
            || value.end_offset > 9_007_199_254_740_991
        {
            return Err(de::Error::custom("invalid bounded transcript quote"));
        }
        Ok(Self {
            kind: value.kind,
            ordinal: value.ordinal,
            source_turn_id: value.source_turn_id,
            source_item_id: value.source_item_id,
            text: value.text,
            comment: value.comment,
            start_offset: value.start_offset,
            end_offset: value.end_offset,
        })
    }
}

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

pub(crate) fn with_context(
    prompt: Prompt,
    original: &Prompt,
    context: &AttachedContexts,
) -> Prompt {
    Prompt {
        context: Some(prompt_context(original.as_str().to_owned(), context)),
        ..prompt
    }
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
