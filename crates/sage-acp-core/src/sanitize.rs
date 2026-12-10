#[path = "sanitize/prose.rs"]
mod prose;
pub use prose::{sanitized_content_output, sanitized_read_output};

#[cfg(test)]
#[path = "sanitize/hardening_tests.rs"]
mod hardening_tests;

#[cfg(test)]
#[path = "sanitize/regression_tests.rs"]
mod regression_tests;

#[cfg(test)]
#[path = "sanitize/review_tests.rs"]
mod review_tests;

use crate::redaction::text::{Mode, clip_display, neutralized, redact, redact_reply};
use sage_acp_protocol::contract::{ContractError, SafeText};
use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};

pub fn normalized_text<const MAX: usize>(
    field: &'static str,
    input: &str,
) -> Result<SafeText<MAX>, ContractError> {
    if input.len() > MAX {
        return SafeText::new(field, input);
    }
    SafeText::new(field, redact_reply(field, input, MAX)?)
}

/// A label is display text, so one longer than `MAX` is clipped after its
/// whole text is redacted rather than refused.
pub fn normalized_label_text<const MAX: usize>(
    field: &'static str,
    input: &str,
) -> Result<SafeText<MAX>, ContractError> {
    let input = neutralized(input, true);
    let redacted = prose::redact_prose(
        field,
        &input,
        input.len().saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES),
    )?;
    SafeText::new(field, clip_display(&redacted, MAX))
}

/// This deliberately has a wider intermediate bound than `SafeText<65536>`: a valid oversized
/// command output must be truncated, not rejected before redaction.
pub fn sanitized_command_output(input: &str) -> Result<String, ContractError> {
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
    redact("toolOutput", &input, maximum_output, Mode::CommandOutput)
}

/// Redacts secrets and neutralizes control characters *before* clipping to `cap`
/// UTF-8 bytes, so secret expansion (`token=x` -> `token=[redacted]`) can never
/// overflow a downstream `SafeText<MAX>` cap and a secret straddling `cap` is
/// never exposed as an unredacted prefix.
pub fn bounded_redacted_output(input: &str, cap: usize) -> String {
    if cap == 0 || input.is_empty() {
        return String::new();
    }
    let max_raw = LIMITS.wire.frame_bytes as usize;
    let raw_slice = if input.len() <= max_raw {
        input
    } else {
        let mut end = max_raw;
        while end > 0 && !input.is_char_boundary(end) {
            end -= 1;
        }
        &input[..end]
    };
    let no_nul = if raw_slice.contains('\0') {
        std::borrow::Cow::Owned(raw_slice.replace('\0', " "))
    } else {
        std::borrow::Cow::Borrowed(raw_slice)
    };
    let clean = neutralized(&no_nul, false);
    let max_redacted = clean
        .len()
        .saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES)
        .max(COMMAND_OUTPUT_REDACTION_BYTES);
    let redacted = redact("toolOutput", &clean, max_redacted, Mode::CommandOutput)
        .unwrap_or_else(|_| "[redacted]".to_owned());
    let mut clipped = clip_display(&redacted, cap);
    if clipped.len() > cap {
        let mut end = cap;
        while end > 0 && !clipped.is_char_boundary(end) {
            end -= 1;
        }
        clipped.truncate(end);
    }
    clipped
}

/// Redacts then clips `input` directly into a `SafeText<MAX>` without failing on
/// redaction growth or embedded NULs.
pub fn bounded_redacted_safe_text<const MAX: usize>(
    field: &'static str,
    input: &str,
) -> Result<SafeText<MAX>, ContractError> {
    SafeText::new(field, bounded_redacted_output(input, MAX))
}

#[cfg(test)]
#[path = "sanitize/tests.rs"]
mod tests;
