const MAX_ACTIVE_EXCERPT_BYTES: usize = 240;

pub(crate) fn canonical_artifact_tool_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    for candidate in [
        "sage_create_artifact",
        "sage_update_artifact",
        "sage_patch_artifact",
    ] {
        if trimmed == candidate
            || trimmed.ends_with(&format!("__{candidate}"))
            || trimmed.ends_with(&format!("_{candidate}"))
            || trimmed.ends_with(&format!("/{candidate}"))
            || trimmed.ends_with(&format!(":{candidate}"))
            || trimmed.ends_with(&format!(".{candidate}"))
        {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn clip_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

pub(crate) fn extract_active_block_excerpt(content: &str, offset: usize) -> Option<String> {
    if content.is_empty() {
        return None;
    }
    let mut safe_offset = offset.min(content.len());
    while safe_offset > 0 && !content.is_char_boundary(safe_offset) {
        safe_offset -= 1;
    }
    let line_start = content[..safe_offset]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let line_end = content[safe_offset..]
        .find('\n')
        .map_or(content.len(), |delta| safe_offset + delta);
    let candidate = content[line_start..line_end].trim();
    let chosen = if !candidate.is_empty() {
        candidate
    } else {
        content[..safe_offset]
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .or_else(|| {
                content[safe_offset..]
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
            })?
    };
    let clipped = clip_utf8_bytes(chosen, MAX_ACTIVE_EXCERPT_BYTES);
    (!clipped.is_empty()).then_some(clipped)
}

pub(crate) fn compute_diff_focus(previous: &str, next: &str) -> (usize, Option<String>) {
    let mut first_diff = 0;
    for (prev_ch, next_ch) in previous.chars().zip(next.chars()) {
        if prev_ch != next_ch {
            break;
        }
        first_diff += next_ch.len_utf8();
    }
    if first_diff >= next.len() {
        let tail = next.len().saturating_sub(1);
        return (next.len(), extract_active_block_excerpt(next, tail));
    }
    (first_diff, extract_active_block_excerpt(next, first_diff))
}

fn decode_json_string_prefix(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut idx = start;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'"' {
            return Some((out, idx + 1));
        }
        if byte != b'\\' {
            let tail = std::str::from_utf8(&bytes[idx..]).ok()?;
            let ch = tail.chars().next()?;
            out.push(ch);
            idx += ch.len_utf8();
            continue;
        }
        if idx + 1 >= bytes.len() {
            break;
        }
        match bytes[idx + 1] {
            b'"' => {
                out.push('"');
                idx += 2;
            }
            b'\\' => {
                out.push('\\');
                idx += 2;
            }
            b'/' => {
                out.push('/');
                idx += 2;
            }
            b'b' => {
                out.push('\u{0008}');
                idx += 2;
            }
            b'f' => {
                out.push('\u{000C}');
                idx += 2;
            }
            b'n' => {
                out.push('\n');
                idx += 2;
            }
            b'r' => {
                out.push('\r');
                idx += 2;
            }
            b't' => {
                out.push('\t');
                idx += 2;
            }
            b'u' => {
                if idx + 6 > bytes.len() {
                    break;
                }
                let hex = std::str::from_utf8(&bytes[idx + 2..idx + 6]).ok()?;
                let code = u16::from_str_radix(hex, 16).ok()?;
                idx += 6;
                if (0xD800..=0xDBFF).contains(&code) {
                    if idx + 6 > bytes.len() || &bytes[idx..idx + 2] != b"\\u" {
                        break;
                    }
                    let low_hex = std::str::from_utf8(&bytes[idx + 2..idx + 6]).ok()?;
                    let low = u16::from_str_radix(low_hex, 16).ok()?;
                    if (0xDC00..=0xDFFF).contains(&low) {
                        let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch);
                        }
                    }
                    idx += 6;
                } else if let Some(ch) = char::from_u32(code as u32) {
                    out.push(ch);
                }
            }
            _ => break,
        }
    }
    Some((out, idx))
}

fn find_top_level_field_value_start(raw: &str, target_key: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut idx = 0;
    let mut depth = 0usize;
    let mut in_string = false;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if in_string {
            if byte == b'\\' {
                idx = idx.saturating_add(2);
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }
        match byte {
            b'{' => {
                depth += 1;
                idx += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                idx += 1;
            }
            b'"' if depth == 1 => {
                let (key, after_key) = decode_json_string_prefix(bytes, idx + 1)?;
                let mut cursor = after_key;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < bytes.len() && bytes[cursor] == b':' {
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                    if key == target_key {
                        return Some(cursor);
                    }
                    idx = cursor;
                    continue;
                }
                idx = after_key;
            }
            b'"' => {
                in_string = true;
                idx += 1;
            }
            _ => idx += 1,
        }
    }
    None
}

pub(crate) fn extract_partial_json_string(raw: &str, field: &str) -> Option<String> {
    let start = find_top_level_field_value_start(raw, field)?;
    let bytes = raw.as_bytes();
    if bytes.get(start).copied() != Some(b'"') {
        return None;
    }
    decode_json_string_prefix(bytes, start + 1).map(|(value, _)| value)
}

pub(crate) fn extract_partial_json_bool(raw: &str, field: &str) -> Option<bool> {
    let start = find_top_level_field_value_start(raw, field)?;
    let tail = raw.get(start..)?;
    if tail.starts_with("true") {
        Some(true)
    } else if tail.starts_with("false") {
        Some(false)
    } else {
        None
    }
}
