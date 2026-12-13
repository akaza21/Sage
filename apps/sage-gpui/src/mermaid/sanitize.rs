//! Fail-closed SVG & HTML security helpers: blocks `file://`, UNC paths, `javascript:`,
//! `<script>`, `<foreignObject>`, and inline `on*` event handlers before render or export.

/// Returns `true` when `raw` contains local `file://` / `smb://` URIs or Windows UNC share paths (`\\server\share`).
pub fn contains_local_or_unc_path(raw: &str) -> bool {
    let compact: String = raw
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .collect();
    for needle in ["file://", "file:\\", "smb://"] {
        if compact.contains(needle) {
            return true;
        }
    }
    has_unc_path(raw)
}

/// Returns `true` when `raw` contains `file://`, `smb://`, `javascript:`, `vbscript:`,
/// `data:text/html`, or Windows UNC share paths (`\\server\share`).
pub fn contains_unsafe_uri_or_path(raw: &str) -> bool {
    if contains_local_or_unc_path(raw) {
        return true;
    }
    let compact: String = raw
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .collect();
    for needle in ["javascript:", "vbscript:", "data:text/html"] {
        if compact.contains(needle) {
            return true;
        }
    }
    false
}

fn has_unc_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if bytes[i] == b'\\' && bytes[i + 1] == b'\\' {
            let mut j = i + 2;
            let host_start = j;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'.' | b'-' | b'_'))
            {
                j += 1;
            }
            if j > host_start
                && j + 1 < bytes.len()
                && bytes[j] == b'\\'
                && (bytes[j + 1].is_ascii_alphanumeric() || matches!(bytes[j + 1], b'$' | b'_'))
            {
                return true;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

/// Returns `true` when an XML/SVG tag attribute slice contains an inline `on*=` event handler.
pub(super) fn has_inline_event_handler(attrs: &str) -> bool {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        let boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if boundary && i + 3 < bytes.len() && bytes[i..i + 2].eq_ignore_ascii_case(b"on") {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j > i + 2 {
                let mut k = j;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if bytes.get(k) == Some(&b'=') {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Strips `<script>`, `<foreignObject>`, and inline `on*` attributes from an SVG string.
pub(super) fn strip_unsafe_svg_markup(raw: &str) -> String {
    let stripped_blocks = strip_element_block(raw, "script");
    let stripped_fo = strip_element_block(&stripped_blocks, "foreignobject");
    strip_event_handler_attrs(&stripped_fo)
}

fn strip_element_block(input: &str, tag_lower: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    let open_pat = format!("<{tag_lower}");
    let close_pat = format!("</{tag_lower}");
    while pos < input.len() {
        let lower_rem = input[pos..].to_ascii_lowercase();
        let Some(rel) = lower_rem.find(&open_pat) else {
            out.push_str(&input[pos..]);
            break;
        };
        let start = pos + rel;
        let after_name = start + open_pat.len();
        let boundary = input
            .as_bytes()
            .get(after_name)
            .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'));
        if !boundary {
            out.push_str(&input[pos..after_name]);
            pos = after_name;
            continue;
        }
        out.push_str(&input[pos..start]);
        let Some(gt_rel) = input[after_name..].find('>') else {
            break;
        };
        let tag_end = after_name + gt_rel + 1;
        if input[after_name..after_name + gt_rel]
            .trim_end()
            .ends_with('/')
        {
            pos = tag_end;
            continue;
        }
        let rem_lower = input[tag_end..].to_ascii_lowercase();
        if let Some(c_rel) = rem_lower.find(&close_pat)
            && let Some(c_gt) = input[tag_end + c_rel..].find('>')
        {
            pos = tag_end + c_rel + c_gt + 1;
        } else {
            break;
        }
    }
    out
}

fn strip_event_handler_attrs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' || bytes.get(i + 1).is_some_and(|b| matches!(b, b'/' | b'!')) {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let Some(rel_end) = input[i..].find('>') else {
            out.push_str(&input[i..]);
            break;
        };
        let tag = &input[i..=i + rel_end];
        out.push_str(&clean_tag_events(tag));
        i += rel_end + 1;
    }
    out
}

fn clean_tag_events(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    let b = tag.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if i > 0
            && b[i - 1].is_ascii_whitespace()
            && i + 3 < b.len()
            && b[i..i + 2].eq_ignore_ascii_case(b"on")
        {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            let mut k = j;
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            if j > i + 2 && b.get(k) == Some(&b'=') {
                k += 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if let Some(&q @ (b'"' | b'\'')) = b.get(k) {
                    k += 1;
                    while k < b.len() && b[k] != q {
                        k += 1;
                    }
                    if k < b.len() {
                        k += 1;
                    }
                } else {
                    while k < b.len() && !b[k].is_ascii_whitespace() && b[k] != b'>' {
                        k += 1;
                    }
                }
                if out.ends_with(' ') {
                    out.pop();
                }
                i = k;
                continue;
            }
        }
        let ch = tag[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
