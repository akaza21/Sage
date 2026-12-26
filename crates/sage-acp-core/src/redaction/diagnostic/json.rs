use super::{
    QUOTE_SCAN_LIMIT, assignment_start, diagnostic_word, sanitize_words, sensitive_key, word_len,
};
use crate::redaction::text::{
    Mode,
    credentials::{decode_key, encode_text, is_one_of},
    paths::absolute_path,
    secrets::REDACTED,
    spans::{self, json_quote, skip_whitespace},
};

#[derive(PartialEq, Eq)]
enum SpanKind {
    Key,
    TextValue,
    EncodedValue,
}

pub(super) fn sanitize_word(
    value: &str,
    token_len: usize,
    json_depth: u8,
) -> Option<(String, usize)> {
    let bytes = value.as_bytes();
    let mut limit = token_len;
    let mut cursor = usize::from(value.starts_with("\"{") || value.starts_with("\"["));
    let mut copied = 0;
    let mut found_key = false;
    let mut output = String::new();
    while cursor < limit {
        if bytes[cursor] != b'"' {
            if found_key
                && matches!(bytes[cursor - 1], b',' | b'}' | b']')
                && assignment_boundary(&value[cursor..])
            {
                output.push_str(&value[copied..cursor]);
                return Some((output, cursor));
            }
            cursor += 1;
            continue;
        }
        let escaped = cursor > 0 && bytes[cursor - 1] == b'\\';
        let start = cursor - usize::from(escaped);
        let Some(end) = quote_end(value, cursor + 1, escaped, limit) else {
            break;
        };
        let key_end = end - 1 - usize::from(escaped);
        let key = &value[cursor + 1..key_end];
        cursor = end;
        let colon = skip_whitespace(value, end);
        if found_key && bytes.get(colon) == Some(&b'=') {
            output.push_str(&value[copied..start]);
            return Some((output, start));
        }
        if bytes.get(colon) != Some(&b':') {
            continue;
        }
        found_key = true;
        if let Some(sanitized) =
            sanitize_span(value, start, end, escaped, json_depth, SpanKind::Key)
        {
            output.extend([&value[copied..start], &sanitized]);
            copied = end;
        }
        let key = decode_key(key, escaped);
        let start = skip_whitespace(value, colon + 1);
        let (end, shown) = if sensitive_key(&key) {
            let end = value_end(value, start);
            if start == end || value[start..].starts_with(REDACTED) {
                cursor = end;
                continue;
            }
            (end, Some(REDACTED.to_owned()))
        } else {
            let Some(delimiter) = json_quote(&value[start..]) else {
                continue;
            };
            let (content, escaped) = (start + delimiter, delimiter == 2);
            let Some(end) = quote_end(value, content, escaped, value.len()) else {
                break;
            };
            let is_short = quote_end(value, content, escaped, content + QUOTE_SCAN_LIMIT).is_some();
            let depth = if is_short { json_depth } else { 1 };
            let kind = if encoded_payload_key(&key) {
                SpanKind::EncodedValue
            } else {
                SpanKind::TextValue
            };
            (end, sanitize_span(value, start, end, escaped, depth, kind))
        };
        let shown = shown.as_deref().unwrap_or(&value[start..end]);
        output.extend([&value[copied..start], shown]);
        copied = end;
        cursor = end;
        if cursor > limit {
            limit = cursor + word_len(&value[cursor..]);
        }
    }
    if !found_key {
        return None;
    }
    let tail = &value[copied..limit];
    let trimmed = tail.trim_start_matches([',', '}', ']']);
    output.push_str(&tail[..tail.len() - trimmed.len()]);
    output.push_str(&sanitize_words(trimmed, 0));
    Some((output, limit))
}

fn assignment_boundary(value: &str) -> bool {
    let token_len = value
        .find(|character: char| {
            character.is_whitespace() || matches!(character, ',' | '{' | '}' | '"')
        })
        .unwrap_or(value.len());
    let token = &value[..token_len];
    let (prefix, bare, suffix) = diagnostic_word(token);
    assignment_start(token, prefix, bare, suffix).is_some() || sensitive_key(bare)
}

pub(super) fn scalar_tail(value: &str, token_len: usize) -> Option<usize> {
    value[..token_len]
        .match_indices(',')
        .find_map(|(index, _)| {
            let tail = &value[index + 1..];
            (tail.starts_with(['{', '[']) || starts_with_pair(tail)).then_some(index)
        })
}

fn starts_with_pair(value: &str) -> bool {
    value.starts_with('"')
        && quote_end(value, 1, false, 1 + QUOTE_SCAN_LIMIT)
            .is_some_and(|end| value[end..].trim_start().starts_with(':'))
}

pub(super) fn container(value: &str) -> Option<usize> {
    (value.starts_with(['{', '[']) && !value.starts_with(REDACTED))
        .then(|| spans::container_end(value, 0, Mode::Diagnostic).unwrap_or(value.len()))
}

fn value_end(value: &str, start: usize) -> usize {
    let secret = &value[start..];
    if let Some(delimiter) = json_quote(secret) {
        let content = start + delimiter;
        quote_end(value, content, delimiter == 2, content + QUOTE_SCAN_LIMIT).unwrap_or(value.len())
    } else {
        start
            + container(secret).unwrap_or_else(|| {
                secret
                    .find(|character: char| {
                        character.is_whitespace() || matches!(character, ',' | '}' | ']')
                    })
                    .unwrap_or(secret.len())
            })
    }
}

fn sanitize_span(
    value: &str,
    start: usize,
    end: usize,
    escaped: bool,
    json_depth: u8,
    kind: SpanKind,
) -> Option<String> {
    let delimiter = 1 + usize::from(escaped);
    let span = &value[start + delimiter..end - delimiter];
    let decoded = decode_key(span, escaped);
    if kind != SpanKind::Key && base64_value(&decoded, kind) && !super::contains_token(&decoded) {
        return None;
    }
    let sanitized = sanitize_words(&decoded, json_depth - 1);
    (sanitized != decoded).then(|| {
        [
            &value[start..start + delimiter],
            &encode_text(&sanitized, escaped),
            &value[end - delimiter..end],
        ]
        .concat()
    })
}

fn encoded_payload_key(key: &str) -> bool {
    is_one_of(
        key,
        &[
            "payload",
            "data",
            "base64",
            "image",
            "image/png",
            "image/jpeg",
            "image/jpg",
        ],
    )
}

fn base64_value(value: &str, kind: SpanKind) -> bool {
    let payload = value.trim_end_matches('=');
    let jpeg = kind == SpanKind::EncodedValue && jpeg_header(value);
    value.len() >= 16
        && value.len().is_multiple_of(4)
        && value.len() - payload.len() <= 2
        && (value.ends_with('=') || jpeg)
        && (jpeg || absolute_path(value, Mode::Diagnostic).is_none())
        && payload
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

fn jpeg_header(value: &str) -> bool {
    if value.len() < 16 || !value.starts_with("/9j/") {
        return false;
    }
    let mut header = [0_u8; 12];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (chunk, bytes) in value.as_bytes()[..16].chunks_exact(4).enumerate() {
        let mut decoded = 0_u32;
        for byte in bytes {
            let Some(index) = alphabet.iter().position(|candidate| candidate == byte) else {
                return false;
            };
            decoded = (decoded << 6) | index as u32;
        }
        header[chunk * 3..chunk * 3 + 3].copy_from_slice(&decoded.to_be_bytes()[1..]);
    }
    let length = u16::from_be_bytes([header[4], header[5]]);
    match header[3] {
        0xe0 => length >= 16 && matches!(&header[6..11], b"JFIF\0" | b"JFXX\0"),
        0xe1 => length >= 8 && &header[6..12] == b"Exif\0\0",
        0xdb => length >= 67 && header[6] & 0x0f <= 3,
        0xc0..=0xcf | 0xdd | 0xe2..=0xef | 0xfe => length >= 2,
        _ => false,
    }
}

fn quote_end(value: &str, cursor: usize, escaped: bool, limit: usize) -> Option<usize> {
    spans::quote_end(value, cursor, b'"', escaped, limit, Mode::Diagnostic)
}
