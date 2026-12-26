#[cfg(test)]
#[path = "sanitize/hardening_tests.rs"]
mod hardening_tests;

use crate::redaction::text::{
    Mode, clip_display, neutralized, redact, redact_prose_hiding_paths, redact_reply,
};
use sage_acp_protocol::contract::{ContractError, SafeText};
use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};
use sage_core::text::{clip_utf8, truncate_utf8};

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
    let redacted = redact(
        field,
        &input,
        input.len().saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES),
        Mode::Prose,
    )?;
    SafeText::new(field, clip_display(&redacted, MAX))
}

const MAX_REDACTED_OUTPUT: usize =
    (LIMITS.wire.frame_bytes as usize).saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES);

fn checked_output(input: &str) -> Result<std::borrow::Cow<'_, str>, ContractError> {
    let maximum = LIMITS.wire.frame_bytes as usize;
    if input.contains('\0') {
        return Err(ContractError::ForbiddenContent {
            field: "toolOutput",
        });
    }
    if input.len() > maximum {
        return Err(ContractError::InvalidLength {
            field: "toolOutput",
            minimum: 0,
            maximum,
        });
    }
    Ok(neutralized(input, false))
}

/// This deliberately has a wider intermediate bound than `SafeText<65536>`: a valid oversized
/// command output must be truncated, not rejected before redaction.
pub fn sanitized_command_output(input: &str) -> Result<String, ContractError> {
    let input = checked_output(input)?;
    redact(
        "toolOutput",
        &input,
        MAX_REDACTED_OUTPUT,
        Mode::CommandOutput,
    )
}

pub fn sanitized_content_output(input: &str) -> Result<String, ContractError> {
    let input = checked_output(input)?;
    redact_prose_hiding_paths("toolOutput", &input, MAX_REDACTED_OUTPUT)
}

/// File-read tool content keeps full credential/secret redaction and home-path
/// shortening without replacing slash-prefixed source literals (e.g. `/api/...`).
pub fn sanitized_read_output(input: &str) -> Result<String, ContractError> {
    let input = checked_output(input)?;
    redact("toolOutput", &input, MAX_REDACTED_OUTPUT, Mode::Prose)
}

/// Redacts secrets and neutralizes control characters *before* clipping to `cap`
/// UTF-8 bytes, so secret expansion (`token=x` -> `token=[redacted]`) can never
/// overflow a downstream `SafeText<MAX>` cap and a secret straddling `cap` is
/// never exposed as an unredacted prefix.
pub fn bounded_redacted_output(input: &str, cap: usize) -> String {
    if cap == 0 || input.is_empty() {
        return String::new();
    }
    let raw = clip_utf8(input, LIMITS.wire.frame_bytes as usize).replace('\0', " ");
    let clean = neutralized(&raw, false);
    let maximum = clean.len().saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES);
    let redacted = redact("toolOutput", &clean, maximum, Mode::CommandOutput)
        .unwrap_or_else(|_| "[redacted]".to_owned());
    let mut clipped = clip_display(&redacted, cap);
    truncate_utf8(&mut clipped, cap);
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

/// Short one-field view of a tool's input, or nothing when it is empty.
pub fn compact_json(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => compact_text(text),
        other => compact_text(&other.to_string()),
    }
    .filter(|text| text != "{}")
}

pub fn compact_text(text: &str) -> Option<String> {
    let text = text.trim();
    let shown = clip_utf8(text, 512);
    let mark = if shown.len() < text.len() { "…" } else { "" };
    (!text.is_empty()).then(|| format!("{shown}{mark}"))
}

#[cfg(test)]
#[path = "sanitize/tests.rs"]
mod tests;
