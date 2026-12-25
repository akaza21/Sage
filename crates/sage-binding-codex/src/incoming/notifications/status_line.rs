use super::super::support::sanitize;
use sage_core::text::clip_utf8;

const ELLIPSIS: char = '\u{2026}';

pub(super) fn status_line(raw: &str, max: usize) -> Option<String> {
    let prefix = clip_utf8(raw, max.saturating_mul(4));
    let collapsed = prefix.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = sanitize(&collapsed);
    if line.trim().is_empty() {
        return None;
    }
    if line.len() <= max && prefix.len() == raw.len() {
        return Some(line);
    }
    let mut clipped = clip_utf8(&line, max.saturating_sub(ELLIPSIS.len_utf8())).to_owned();
    clipped.push(ELLIPSIS);
    Some(clipped)
}
