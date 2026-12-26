use super::Mode;

pub(crate) const MAX_VALUE_BYTES: usize = 8192;
pub(crate) const MAX_VALUE_NEWLINES: usize = 64;
pub(crate) const DIAGNOSTIC_BYTES: usize = 1024;
/// The furthest past its start that any prose rule reads to decide a span: a
/// quoted or bracketed value, a private key's end line, or the name of a
/// folder beside the home folder.
pub(crate) const MAX_SPAN_BYTES: usize = larger(
    MAX_VALUE_BYTES,
    larger(super::pem::QUOTE_SCAN_LIMIT, super::home::NAME_MAX),
);

const fn larger(left: usize, right: usize) -> usize {
    if left > right { left } else { right }
}

pub(crate) fn byte_limit(mode: Mode) -> usize {
    if mode == Mode::Diagnostic {
        DIAGNOSTIC_BYTES
    } else {
        MAX_VALUE_BYTES
    }
}

pub(crate) fn quote_end(
    value: &str,
    mut cursor: usize,
    quote: u8,
    escaped_quote: bool,
    limit: usize,
    mode: Mode,
) -> Option<usize> {
    let bytes = value.as_bytes();
    let limit = limit.min(bytes.len());
    let mut escaped = false;
    let mut newlines = 0;
    while cursor < limit {
        newlines += usize::from(bytes[cursor] == b'\n');
        if mode != Mode::Diagnostic && newlines >= MAX_VALUE_NEWLINES {
            return None;
        }
        if escaped_quote && bytes[cursor] == b'\\' {
            let start = cursor;
            while cursor < limit && bytes[cursor] == b'\\' {
                cursor += 1;
            }
            if cursor < limit && bytes[cursor] == quote {
                cursor += 1;
                if (cursor - start - 1) % 4 == 1 {
                    return Some(cursor);
                }
            }
            continue;
        }
        let byte = bytes[cursor];
        cursor += 1;
        if escaped {
            escaped = false;
        } else if !escaped_quote && byte == quote {
            if quote != b'\'' || !value[cursor..].starts_with(char::is_alphanumeric) {
                return Some(cursor);
            }
        } else if !escaped_quote && byte == b'\\' && quote != b'\'' {
            escaped = true;
        }
    }
    None
}

pub(crate) fn container_end(value: &str, start: usize, mode: Mode) -> Option<usize> {
    let bytes = value.as_bytes();
    let limit = start.saturating_add(byte_limit(mode)).min(bytes.len());
    let mut cursor = start;
    let mut depth = 0usize;
    let mut newlines = 0;
    while cursor < limit {
        let mut end = cursor + 1;
        match bytes[cursor] {
            quote @ (b'"' | b'\'') => end = quote_end(value, end, quote, false, limit, mode)?,
            b'\\' if bytes.get(end) == Some(&b'"') => {
                end = quote_end(value, end + 1, b'"', true, limit, mode)?;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(end);
                }
            }
            _ => {}
        }
        newlines += newline_count(&bytes[cursor..end]);
        if mode != Mode::Diagnostic && newlines >= MAX_VALUE_NEWLINES {
            return None;
        }
        cursor = end;
    }
    None
}

pub(crate) fn newline_count(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
}

pub(crate) fn skip_whitespace(value: &str, at: usize) -> usize {
    value.len() - value[at..].trim_start().len()
}

/// The length of the JSON quote `value` starts with, which is escaped when the
/// JSON is itself written inside a string.
pub(crate) fn json_quote(value: &str) -> Option<usize> {
    if value.starts_with("\\\"") {
        Some(2)
    } else {
        value.starts_with('"').then_some(1)
    }
}
