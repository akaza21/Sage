fn holds_any(raw: &str, needles: [&str; 3]) -> bool {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    needles.iter().any(|needle| compact.contains(needle))
}

pub(super) fn contains_local_or_unc_path(raw: &str) -> bool {
    holds_any(raw, ["file://", "file:\\", "smb://"]) || has_unc_path(raw)
}

pub(super) fn contains_unsafe_uri_or_path(raw: &str) -> bool {
    contains_local_or_unc_path(raw)
        || holds_any(raw, ["javascript:", "vbscript:", "data:text/html"])
}

fn has_unc_path(mut raw: &str) -> bool {
    let in_host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let in_share = |c: char| c.is_ascii_alphanumeric() || matches!(c, '$' | '_');
    while let Some(at) = raw.find(r"\\") {
        let host = &raw[at + 2..];
        raw = host.trim_start_matches(in_host);
        let share = raw.strip_prefix('\\');
        if raw.len() < host.len() && share.is_some_and(|share| share.starts_with(in_share)) {
            return true;
        }
    }
    false
}

pub(super) fn has_inline_event_handler(attrs: &str) -> bool {
    let bytes = attrs.as_bytes();
    let mut quote = None;
    bytes.iter().enumerate().any(|(at, &byte)| {
        match quote {
            Some(open) if open == byte => quote = None,
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            None if at == 0 || bytes[at - 1].is_ascii_whitespace() => {
                return names_a_handler(&bytes[at..]);
            }
            _ => {}
        }
        false
    })
}

fn names_a_handler(attr: &[u8]) -> bool {
    let Some((on, event)) = attr.split_at_checked(2) else {
        return false;
    };
    let name = event.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    on.eq_ignore_ascii_case(b"on") && name > 0 && event[name..].trim_ascii_start().starts_with(b"=")
}
