use super::neutralized;
use crate::acp::core::redaction::text::{self, Mode};
use sage_acp_protocol::contract::ContractError;
use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};

pub(crate) fn sanitized_content_output(input: &str) -> Result<String, ContractError> {
    let maximum_input = LIMITS.wire.frame_bytes as usize;
    let maximum_output = maximum_input.saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES);
    if input.contains('\0') {
        return Err(ContractError::ForbiddenContent {
            field: "toolOutput",
        });
    }
    if input.len() > maximum_input {
        return Err(ContractError::InvalidLength {
            field: "toolOutput",
            minimum: 0,
            maximum: maximum_input,
        });
    }

    let input = neutralized(input, false);
    text::redact_prose_hiding_paths("toolOutput", &input, maximum_output)
}

/// File-read tool content keeps full credential/secret redaction and home-path
/// shortening without replacing slash-prefixed source literals (e.g. `/api/...`).
pub(crate) fn sanitized_read_output(input: &str) -> Result<String, ContractError> {
    let maximum_input = LIMITS.wire.frame_bytes as usize;
    let maximum_output = maximum_input.saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES);
    if input.contains('\0') {
        return Err(ContractError::ForbiddenContent {
            field: "toolOutput",
        });
    }
    if input.len() > maximum_input {
        return Err(ContractError::InvalidLength {
            field: "toolOutput",
            minimum: 0,
            maximum: maximum_input,
        });
    }

    let input = neutralized(input, false);
    text::redact("toolOutput", &input, maximum_output, Mode::Prose)
}

pub(super) fn redact_prose(
    field: &'static str,
    input: &str,
    maximum: usize,
) -> Result<String, ContractError> {
    text::redact(field, input, maximum, Mode::Prose)
}
