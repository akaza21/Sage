use super::{
    Mode,
    credentials::{decode_key, encode_text, sensitive_key},
    paths::absolute_path,
    secrets::Bounded,
    spans::{json_quote, skip_whitespace},
};
use sage_acp_protocol::contract::ContractError;
use std::borrow::Cow;

pub(super) fn redact<'a>(
    input: &'a str,
    maximum: usize,
    mode: Mode,
    path_display: super::prose::ProsePaths,
    field: &'static str,
    require_complete: bool,
) -> Result<Cow<'a, str>, ContractError> {
    let mut cursor = 0;
    let mut copied = 0;
    let mut output = Bounded::new(field, maximum);
    while let Some(found) = input[cursor..].find('"') {
        let open = cursor + found;
        let escaped = input[..open].ends_with('\\');
        let Some(end) = quote_end(input, open + 1, escaped) else {
            break;
        };
        let key = decode_key(&input[open + 1..end - 1 - usize::from(escaped)], escaped);
        cursor = end;
        let colon = skip_whitespace(input, end);
        if !input[colon..].starts_with(':') || sensitive_key(&key) {
            continue;
        }
        let start = skip_whitespace(input, colon + 1);
        let Some(delimiter) = json_quote(&input[start..]) else {
            continue;
        };
        let (start, escaped) = (start + delimiter, delimiter == 2);
        let bounded_end = quote_end(input, start, escaped);
        let any_end = || {
            let mode = Mode::Diagnostic;
            super::spans::quote_end(input, start, b'"', escaped, input.len(), mode)
        };
        let Some(end) = bounded_end.or_else(any_end) else {
            break;
        };
        cursor = end;
        // Complete approval summaries scan the already-bounded argument
        // string too, so a long value cannot swallow subsequent fields.
        if bounded_end.is_none() && !require_complete {
            continue;
        }
        let decoded = decode_key(&input[start..end - delimiter], escaped);
        if mode == Mode::Permission
            && decoded
                .split_whitespace()
                .any(|token| absolute_path(token, mode).is_some())
        {
            return Err(ContractError::ForbiddenContent {
                field: "permissionCommand",
            });
        }
        let sanitized = match mode {
            Mode::Prose | Mode::Answer => {
                let redacted =
                    super::prose::redact_prose(field, &decoded, maximum, path_display, mode)?;
                if require_complete && redacted.truncated {
                    return Err(ContractError::ForbiddenContent { field });
                }
                redacted.text
            }
            _ => super::command::redact(field, &decoded, maximum, mode)?,
        };
        if sanitized != decoded {
            output.push(&input[copied..start])?;
            output.push(&encode_text(&sanitized, escaped))?;
            output.push(&input[end - delimiter..end])?;
            copied = end;
        }
    }
    if copied == 0 {
        return Ok(Cow::Borrowed(input));
    }
    output.push(&input[copied..])?;
    Ok(Cow::Owned(output.text))
}

fn quote_end(value: &str, cursor: usize, escaped: bool) -> Option<usize> {
    super::spans::quote_end(
        value,
        cursor,
        b'"',
        escaped,
        cursor.saturating_add(super::spans::MAX_VALUE_BYTES),
        Mode::CommandOutput,
    )
}
