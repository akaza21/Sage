const QUOTE_SCAN_LIMIT: usize = 1024;

#[path = "diagnostic/json.rs"]
mod json;
#[path = "diagnostic/url.rs"]
mod url;

use super::text::{
    breaks_a_token,
    credentials::{
        attached_short_value, auth_scheme, contains_token, has_userinfo, is_one_of,
        is_sensitive_prose_flag, public_token_key, sensitive_assignment, sensitive_key,
        url_userinfo,
    },
    next_token,
    paths::{PathContext, PathMode, absolute_path},
    pem::{redact_pem, scan_window},
    secrets::REDACTED,
};
use url::sanitize_http_url_token;

const CLOSERS: [char; 10] = ['"', '\'', '`', ')', ']', '}', '>', ',', ';', '.'];

pub fn sanitize_diagnostic_text(value: &str) -> String {
    super::text::redact(
        "diagnostic",
        value,
        value.len().saturating_mul(10),
        PathMode::Diagnostic,
    )
    .unwrap_or_else(|_| "[redacted]".to_owned())
}

pub(super) fn render(value: &str) -> String {
    sanitize_words(value, 2)
}

fn sanitize_words(value: &str, json_depth: u8) -> String {
    let value = redact_pem(value);
    let value = value.as_ref();
    let mut output = String::with_capacity(value.len());
    // redact_next consumes the value after a key, separator, or auth scheme.
    // separator_key permits a standalone ':'/'=' after a sensitive key.
    let mut redact_next = false;
    let mut separator_key = false;
    let mut separator_colon_key = false;
    let mut remaining = value;
    let mut word_end = 0;
    let mut json_tail = false;
    let mut paths = PathContext::default();
    while !remaining.is_empty() {
        let trimmed = if redact_next {
            remaining.trim_start_matches(char::is_whitespace)
        } else {
            remaining.trim_start_matches(breaks_a_token)
        };
        let whitespace = &remaining[..remaining.len() - trimmed.len()];
        output.push_str(whitespace);
        paths.redact("", whitespace, "", PathMode::Diagnostic);
        remaining = trimmed;
        if remaining.is_empty() {
            break;
        }
        let position = value.len() - remaining.len();
        if position >= word_end {
            word_end = position + next_token(remaining, redact_next).0.len();
        }
        let token_len = word_end - position;
        let token = &remaining[..token_len];
        let (prefix, bare, suffix) = diagnostic_word(token);
        if separator_key && (bare == "=" || (bare == ":" && separator_colon_key)) {
            output.push_str(token);
            redact_next = true;
            separator_key = false;
            paths.end_span(token);
            remaining = &remaining[token_len..];
            continue;
        }
        let assignment = assignment_start(token, prefix, bare, suffix);
        let value_start = assignment.map(|(start, _)| start);
        if json_depth > 0
            && !redact_next
            && value_start.is_none()
            && let Some((text, consumed)) = json::sanitize_word(remaining, token_len, json_depth)
        {
            output.push_str(&text);
            paths.end_span(&remaining[..consumed]);
            remaining = &remaining[consumed..];
            separator_key = false;
            json_tail = true;
            continue;
        }
        let value_start = value_start.or_else(|| {
            bare.split_once('=')
                .filter(|(key, value)| {
                    !key.is_empty()
                        && !value.is_empty()
                        && !value.starts_with('=')
                        && !public_token_key(key)
                })
                .map(|(key, _)| prefix.len() + key.len() + 1)
        });
        let lower = if redact_next || value_start.is_some() {
            String::new()
        } else {
            bare.to_ascii_lowercase()
        };
        let secret_prefix =
            if value_start.is_some_and(|start| token[..start - 1].ends_with(['"', '\''])) {
                prefix.trim_end_matches(['"', '\''])
            } else {
                prefix
            };
        let scheme = bare.rsplit([':', '=']).next().is_some_and(auth_scheme);
        let mut consumed = token_len;
        let mut next = false;
        if matches!(bare, "redacted" | "path") && prefix.ends_with('[') && suffix.starts_with(']') {
            output.push_str(token);
        } else if !redact_next
            && let Some((sanitized_url, url_suffix)) =
                sanitize_http_url_token(token, prefix, bare, suffix)
        {
            output.extend([prefix, &sanitized_url, url_suffix]);
        } else if redact_next || value_start.is_some() {
            let start = value_start.unwrap_or_default();
            let value = &remaining[start..];
            let kept = if redact_next { "" } else { secret_prefix };
            if !redact_next && assignment.is_some_and(|(_, empty)| empty) {
                if bare
                    .trim_end_matches(':')
                    .trim_matches(['"', '\''])
                    .eq_ignore_ascii_case("bearer")
                {
                    output.extend([prefix, REDACTED, suffix]);
                } else {
                    output.push_str(token);
                }
                next = true;
            } else if let Some(length) = json::container(value).or_else(|| quoted_value(value)) {
                output.extend([kept, REDACTED]);
                consumed = start + length;
            } else if json_tail
                && value_start.is_some()
                && let Some(length) = json::scalar_tail(value, token_len - start)
            {
                output.extend([secret_prefix, REDACTED]);
                consumed = start + length;
            } else {
                let is_quoted = token.starts_with(['"', '\'']);
                let kept = if is_quoted { kept } else { secret_prefix };
                output.extend([kept, REDACTED, suffix]);
                next = scheme || start == token.len() || (redact_next && bare == ":");
            }
        } else if token
            .strip_prefix(REDACTED)
            .is_some_and(|tail| tail.starts_with(char::is_alphanumeric))
        {
            output.push_str(REDACTED);
        } else if attached_short_value(bare)
            && let Some(length) = super::text::values::attached_flag_end(
                &remaining[prefix.len()..],
                PathMode::Diagnostic,
            )
        {
            consumed = prefix.len() + length;
            let (_, _, ending) = diagnostic_word(&remaining[..consumed]);
            output.extend([prefix, REDACTED, ending]);
        } else if contains_token(bare) || attached_short_value(bare) {
            output.extend([prefix, REDACTED, suffix]);
        } else if let Some((start, end)) = url_userinfo(bare)
            && !has_userinfo(&bare[end..])
            && absolute_path(&bare[end + 1..], PathMode::Diagnostic).is_none()
        {
            output.extend([prefix, &bare[..start], REDACTED, &bare[end..], suffix]);
        } else if let Some(length) =
            paths.redact(token, "", &remaining[token_len..], PathMode::Diagnostic)
        {
            consumed += length;
            let (ending_body, ending) = if length == 0 {
                (bare, suffix)
            } else {
                let (_, body, ending) = diagnostic_word(&remaining[..consumed]);
                (body, ending)
            };
            let colons = &ending_body[ending_body.trim_end_matches(':').len()..];
            output.extend([prefix, "[path]", colons, ending]);
        } else if has_userinfo(bare) {
            output.extend([prefix, REDACTED, suffix]);
        } else {
            output.push_str(token);
            next = auth_scheme(&lower) || is_sensitive_prose_flag(bare);
        }
        separator_key = sensitive_key(&lower);
        separator_colon_key = diagnostic_assignment(lower.trim_end_matches(':'), ':', "value");
        redact_next = next;
        paths.end_span(&remaining[..consumed]);
        remaining = &remaining[consumed..];
        json_tail = false;
    }
    output
}

fn word_len(value: &str) -> usize {
    value.find(char::is_whitespace).unwrap_or(value.len())
}

fn assignment_start(token: &str, prefix: &str, bare: &str, suffix: &str) -> Option<(usize, bool)> {
    let body = &token[prefix.len()..];
    let separator = body.find([':', '='])?;
    let first_key = body[..separator].trim_matches(['"', '\'']);
    let colon_assignment = body.as_bytes()[separator] == b':'
        && (body[..separator].ends_with('"') || sensitive_key(first_key) || auth_scheme(first_key));
    if !colon_assignment && let Some(index) = body.find('=') {
        let key = body[..index]
            .rsplit(['?', '&'])
            .next()
            .unwrap_or_default()
            .trim_matches(['"', '\'']);
        let value = &body[index + 1..];
        if !key.is_empty()
            && !public_token_key(key)
            && (!value.is_empty() || sensitive_key(key))
            && key.chars().all(|character| {
                character.is_ascii_alphanumeric()
                    || matches!(character, '_' | '-' | '.' | ':' | '[' | ']')
            })
            && !value.starts_with('=')
        {
            if bare.ends_with('=') && prefix.contains(['"', '\'']) && suffix.contains(['"', '\'']) {
                return None;
            }
            return Some((prefix.len() + index + 1, false));
        }
    }
    let index = body.find(':')?;
    if body[..index].ends_with('"') {
        return None;
    }
    let key = body[..index].trim_matches(['"', '\'']).to_ascii_lowercase();
    if !diagnostic_assignment(&key, ':', &body[index + 1..]) && !auth_scheme(&key) {
        return None;
    }
    let empty = body[index + 1..]
        .trim_matches(['"', '\'', '}', ']'])
        .is_empty();
    if empty
        && !body[..index].ends_with(['"', '\''])
        && prefix.contains(['"', '\''])
        && suffix.contains(['"', '\''])
    {
        return None;
    }
    Some((prefix.len() + index + 1, empty))
}

fn diagnostic_word(token: &str) -> (&str, &str, &str) {
    let bare_start = token.trim_start_matches(['"', '\'', '`', '(', '[', '{', '<', ',', ';']);
    let prefix_len = token.len() - bare_start.len();
    let mut bare = bare_start.trim_end_matches(CLOSERS);
    let drive_root = matches!(bare.as_bytes(), [drive, b':', _] if drive.is_ascii_alphabetic());
    if !drive_root && bare.ends_with('\\') && bare_start[bare.len()..].starts_with('"') {
        bare = &bare[..bare.len() - 1];
    }
    (&token[..prefix_len], bare, &bare_start[bare.len()..])
}

fn diagnostic_assignment(key: &str, separator: char, value: &str) -> bool {
    sensitive_assignment(key, separator, value)
        || (separator == ':' && is_one_of(key, &["credentials", "passwords"]))
}

fn quoted_value(value: &str) -> Option<usize> {
    let quote = *value.as_bytes().first()?;
    if !matches!(quote, b'"' | b'\'') {
        return None;
    }
    let window = scan_window(value);
    let is_whole = window.len() == value.len();
    let mode = PathMode::Diagnostic;
    let Some(end) = super::text::spans::quote_end(value, 1, quote, false, window.len(), mode)
    else {
        return (!is_whole || quote == b'\'').then_some(value.len());
    };
    let boundary = end + word_len(&window[end..]);
    if boundary == window.len() && !is_whole && !value[boundary..].starts_with(char::is_whitespace)
    {
        return Some(value.len());
    }
    Some(end + window[end..boundary].trim_end_matches(CLOSERS).len())
}

#[cfg(test)]
#[path = "diagnostic/tests.rs"]
mod tests;
