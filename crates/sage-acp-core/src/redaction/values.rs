use super::answers::Expected;
use super::credentials::{
    attached_short_value, is_sensitive_prose_flag, sensitive_assignment, sensitive_flag,
    sensitive_key,
};
use super::paths::PathMode;
use super::prose::is_non_secret_prose_literal;
use super::secrets::{Bounded, REDACTED};
use super::spans::{MAX_VALUE_BYTES, MAX_VALUE_NEWLINES, newline_count, skip_whitespace};
use sage_acp_protocol::contract::ContractError;
use sage_core::text::clip_utf8;
use std::borrow::Cow;

pub(crate) const SECRET_LIMIT: &str = "[secret limit]";

#[derive(Default)]
pub(crate) struct ValueBudget {
    bytes: usize,
    newlines: usize,
}

impl ValueBudget {
    pub(crate) fn exhausted(&mut self, body: &str, whitespace: &str) -> bool {
        self.bytes = self
            .bytes
            .saturating_add(body.len())
            .saturating_add(whitespace.len());
        self.newlines = self
            .newlines
            .saturating_add(newline_count(whitespace.as_bytes()));
        self.bytes > MAX_VALUE_BYTES || self.newlines >= MAX_VALUE_NEWLINES
    }
}

pub(crate) struct RedactedValues<'a> {
    pub text: Cow<'a, str>,
    pub exhausted: bool,
}

pub(crate) fn redact_values<'a>(
    field: &'static str,
    input: &'a str,
    maximum: usize,
    mode: PathMode,
) -> Result<RedactedValues<'a>, ContractError> {
    let bytes = input.as_bytes();
    let mut output = Bounded::new(field, maximum);
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let found = match bytes[index] {
            b'=' | b':' => assignment_start(input, index, mode),
            b'-' if input[..index]
                .chars()
                .next_back()
                .is_none_or(super::breaks_a_token) =>
            {
                quoted_flag(input, index, mode)
            }
            _ => None,
        };
        index += 1;
        let Some((start, value, expected)) = found else {
            continue;
        };
        if start < copied || value >= bytes.len() || bytes[value..].starts_with(b"$(") {
            continue;
        }
        let (mut end, exhausted, closed) = value_end(input, value, mode);
        if super::credentials::auth_scheme(&input[value..end]) {
            end = value_end(input, skip_whitespace(input, end), mode).0;
        }
        if mode == PathMode::Answer
            && !expected.hides(clip_utf8(&input[value..end], MAX_VALUE_BYTES))
        {
            continue;
        }
        index = end.max(index);
        let is_open = !closed && quote_at(bytes, value).is_none() && has_quote(input, value);
        let is_literal = || mode.is_prose() && is_non_secret_prose_literal(&input[value..end]);
        if !exhausted && (is_open || is_literal()) {
            continue;
        }
        output.push(&input[copied..start])?;
        if start != value {
            output.push(REDACTED)?;
        } else {
            output.push("\"[redacted]\"")?;
            if mode == PathMode::CommandOutput
                && matches!(bytes.get(end), Some(b',' | b';' | b'}' | b']'))
            {
                output.push(" ")?;
            }
        }
        if exhausted {
            return Ok(RedactedValues {
                text: Cow::Owned(output.text),
                exhausted,
            });
        }
        copied = end;
    }
    let text = if copied == 0 && input.len() <= maximum {
        Cow::Borrowed(input)
    } else {
        output.push(&input[copied..])?;
        Cow::Owned(output.text)
    };
    Ok(RedactedValues {
        text,
        exhausted: false,
    })
}

fn assignment_start(
    input: &str,
    separator: usize,
    mode: PathMode,
) -> Option<(usize, usize, Expected)> {
    let bytes = input.as_bytes();
    let before = &input[..separator];
    let key_end = before
        .trim_end_matches(|character: char| {
            character.is_ascii_whitespace() || is_wrapper(character)
        })
        .len();
    let key_start = before[..key_end].trim_end_matches(is_key_character).len();
    let key = &before[key_start..key_end];
    let previous = before[..key_start].bytes().next_back();
    if key.is_empty() || previous == Some(b'/') {
        return None;
    }
    let after = &input[separator + 1..];
    let value = input.len() - after.trim_ascii_start().len();
    let literal = first_word(&input[value..]);
    let structured = bytes[separator] == b':' && before[key_end..].contains(['"', '\'']);
    let is_session_id = || super::credentials::is_non_secret_prose_session_id(key, literal);
    let is_test_count = || {
        previous.is_none_or(|byte| byte.is_ascii_whitespace())
            && value > separator + 1
            && input[key_start..=separator].eq_ignore_ascii_case("pass:")
            && super::credentials::is_test_count(literal)
    };
    if (mode.is_prose() && is_session_id())
        || is_test_count()
        || !((structured && sensitive_key(key))
            || sensitive_assignment(key, char::from(bytes[separator]), literal))
    {
        return None;
    }
    let next = bytes.get(value).copied();
    let is_quoted_operator = key_end == separator
        && matches!(previous, Some(b'\'' | b'"'))
        && next == previous
        && bytes.get(value + 1).is_none_or(u8::is_ascii_whitespace);
    let compound = structured
        || matches!(previous, Some(b'=' | b',' | b';' | b'{' | b':'))
        || matches!(bytes.get(value + literal.len()), Some(b',' | b';'))
        || matches!(next, Some(b'{' | b'['));
    if is_quoted_operator
        || !(compound || quote_at(bytes, value).is_some() || has_quote(input, value))
    {
        return None;
    }
    let spaced = value > separator + 1
        || bytes[key_end..separator]
            .iter()
            .any(u8::is_ascii_whitespace);
    let start = if spaced && mode != PathMode::Permission {
        value
    } else {
        before[..key_start].trim_end_matches(is_wrapper).len()
    };
    Some((start, value, Expected::after(key)))
}

pub(crate) fn attached_flag_end(input: &str, mode: PathMode) -> Option<usize> {
    let (start, value, _) = quoted_flag(input, 0, mode)?;
    (start == 0).then(|| value_end(input, value, mode).0)
}

fn quoted_flag(input: &str, start: usize, mode: PathMode) -> Option<(usize, usize, Expected)> {
    let flag = input[start..]
        .split(|character: char| {
            character.is_ascii_whitespace() || matches!(character, '=' | '\'' | '"')
        })
        .next()?;
    let end = start + flag.len();
    let after = &input[end..];
    let after = after
        .strip_prefix('=')
        .filter(|_| mode == PathMode::Answer && sensitive_flag(flag))
        .unwrap_or_else(|| after.trim_ascii_start());
    let value = input.len() - after.len();
    let attached =
        end == value && (matches!(flag, "-p" | "-P" | "-u" | "-U") || attached_short_value(flag));
    if !attached && !is_sensitive_prose_flag(flag) {
        return None;
    }
    quote_at(input.as_bytes(), value)?;
    let expected = match flag.as_bytes().get(1) {
        Some(b'u' | b'U') if attached => Expected::Login,
        _ if attached => Expected::Any,
        _ => Expected::after(flag),
    };
    Some((if attached { start } else { value }, value, expected))
}

fn value_end(input: &str, start: usize, mode: PathMode) -> (usize, bool, bool) {
    let bytes = input.as_bytes();
    let fragment = &input[start..];
    if fragment.starts_with(['{', '[']) && !fragment.starts_with(REDACTED) {
        return match super::spans::container_end(input, start, mode) {
            Some(end) => (end, false, true),
            None => (input.len(), true, false),
        };
    }
    if quote_at(bytes, start).is_none() && !has_quote(input, start) {
        return (super::scalars::value_end(input, start), false, false);
    }
    let limit = start.saturating_add(super::spans::byte_limit(mode));
    let mut index = start;
    let mut newlines = 0;
    let mut closed = false;
    while index < bytes.len() {
        if let Some((quote, escaped)) = quote_at(bytes, index) {
            let content = index + 1 + usize::from(escaped);
            let Some(end) = super::spans::quote_end(input, content, quote, escaped, limit, mode)
            else {
                let exhausted = fragment.len() >= MAX_VALUE_BYTES
                    || fragment.split('\n').nth(MAX_VALUE_NEWLINES).is_some();
                return (input.len(), exhausted, false);
            };
            newlines += newline_count(&bytes[index..end]);
            if mode != PathMode::Diagnostic && newlines >= MAX_VALUE_NEWLINES {
                return (input.len(), true, false);
            }
            index = end;
            closed = true;
        } else if bytes[index].is_ascii_whitespace()
            || matches!(bytes[index], b',' | b';' | b'}' | b']')
        {
            break;
        } else {
            index += 1;
        }
    }
    (index, false, closed)
}

fn first_word(input: &str) -> &str {
    let word = input
        .split(|character: char| character.is_ascii_whitespace() || "=:,;}]".contains(character));
    word.into_iter().next().unwrap_or(input)
}

fn has_quote(input: &str, start: usize) -> bool {
    first_word(&input[start..]).contains(['\'', '"'])
}

fn quote_at(bytes: &[u8], index: usize) -> Option<(u8, bool)> {
    match bytes.get(index) {
        Some(quote @ (b'\'' | b'"')) => Some((*quote, false)),
        Some(b'\\') if bytes.get(index + 1) == Some(&b'"') => Some((b'"', true)),
        _ => None,
    }
}

fn is_key_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || r"_-.$\[]".contains(character)
}

fn is_wrapper(character: char) -> bool {
    matches!(character, '\'' | '"' | '`' | '\\')
}
