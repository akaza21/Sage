use super::{MAX_REDACTED_OUTPUT, checked_output};
use crate::redaction::text::{self, Mode};
use sage_acp_protocol::contract::ContractError;

pub fn sanitized_content_output(input: &str) -> Result<String, ContractError> {
    let input = checked_output(input)?;
    text::redact_prose_hiding_paths("toolOutput", &input, MAX_REDACTED_OUTPUT)
}

/// File-read tool content keeps full credential/secret redaction and home-path
/// shortening without replacing slash-prefixed source literals (e.g. `/api/...`).
pub fn sanitized_read_output(input: &str) -> Result<String, ContractError> {
    let input = checked_output(input)?;
    text::redact("toolOutput", &input, MAX_REDACTED_OUTPUT, Mode::Prose)
}

pub(super) fn redact_prose(
    field: &'static str,
    input: &str,
    maximum: usize,
) -> Result<String, ContractError> {
    text::redact(field, input, maximum, Mode::Prose)
}
