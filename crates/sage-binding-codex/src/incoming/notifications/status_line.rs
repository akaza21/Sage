use super::super::support::sanitize;

const ELLIPSIS: char = '\u{2026}';

pub(super) fn status_line(raw: &str, max: usize) -> Option<String> {
    let prefix = clip(raw, max.saturating_mul(4));
    let collapsed = prefix.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = sanitize(&collapsed);
    if line.trim().is_empty() {
        return None;
    }
    if line.len() <= max && prefix.len() == raw.len() {
        return Some(line);
    }
    let mut clipped = clip(&line, max.saturating_sub(ELLIPSIS.len_utf8())).to_owned();
    clipped.push(ELLIPSIS);
    Some(clipped)
}

fn clip(value: &str, max: usize) -> &str {
    if value.len() <= max {
        return value;
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
