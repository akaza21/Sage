use sage_core::text::clip_utf8;
use std::borrow::Cow;

pub(crate) const QUOTE_SCAN_LIMIT: usize = 1024;

pub(crate) fn scan_window(value: &str) -> &str {
    clip_utf8(value, QUOTE_SCAN_LIMIT)
}

pub(crate) fn redact_pem(value: &str) -> Cow<'_, str> {
    redact_pem_with_status(value).text
}

pub(crate) struct RedactedPem<'a> {
    pub text: Cow<'a, str>,
    pub truncated: bool,
}

pub(crate) fn redact_pem_with_status(value: &str) -> RedactedPem<'_> {
    let mut remaining = value;
    let mut output = String::new();
    let mut truncated = false;
    while let Some((start, label)) = private_key_begin(remaining) {
        output.extend([&remaining[..start], "[redacted]"]);
        let block = &remaining[start..];
        let end = label.and_then(|label| {
            let end = format!("-----END {label}-----");
            scan_window(block).find(&end).map(|index| index + end.len())
        });
        truncated |= end.is_none();
        remaining = &block[end.unwrap_or(block.len())..];
    }
    let text = if output.is_empty() {
        Cow::Borrowed(value)
    } else {
        output.push_str(remaining);
        Cow::Owned(output)
    };
    RedactedPem { text, truncated }
}

fn private_key_begin(value: &str) -> Option<(usize, Option<&str>)> {
    const BEGIN: &str = "-----BEGIN ";
    value.match_indices(BEGIN).find_map(|(start, _)| {
        let remaining = &value[start + BEGIN.len()..];
        let header = scan_window(remaining);
        let Some(end) = header.find("-----") else {
            return (header.len() < remaining.len()).then_some((start, None));
        };
        let label = &header[..end];
        (label.ends_with("PRIVATE KEY") && !label.contains(['\r', '\n']))
            .then_some((start, Some(label)))
    })
}
