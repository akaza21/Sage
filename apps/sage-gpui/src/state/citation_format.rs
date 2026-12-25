//! Pure citation bounding, preview truncation, and composer prompt serialization helpers.

use sage_acp_core::attached_file_part;

use super::{CitationSource, ComposerAttachment, ComposerCitationMeta, ComposerContextChip};

pub(super) const MAX_CITATION_QUOTE_BYTES: usize = 1024;
pub(super) const MAX_CITATION_COMMENT_BYTES: usize = 2048;
pub(super) const MAX_CITATION_LABEL_BYTES: usize = 160;
pub const LINE_COMMENT_LABEL: &str = "Comment · ";
pub(super) const CONTEXT_START: &str = "[Context: ";
const CITATION_CHIP_PREVIEW_CHARS: usize = 56;

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}

pub(super) fn sanitize_multiline_bounded(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    truncate_utf8_bytes(&cleaned, max_bytes)
}

pub(super) fn sanitize_single_line_bounded(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    truncate_utf8_bytes(&cleaned, max_bytes)
}

pub(super) fn citation_chip_label(quote: &str) -> String {
    let collapsed = quote
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.chars().count() <= CITATION_CHIP_PREVIEW_CHARS {
        collapsed
    } else {
        let prefix: String = collapsed
            .chars()
            .take(CITATION_CHIP_PREVIEW_CHARS.saturating_sub(1))
            .collect();
        format!("{prefix}…")
    }
}

/// Serializes a staged citation chip cleanly for prompt submission (no `[Context: ...]` wrapper).
pub fn format_citation_payload(meta: &ComposerCitationMeta) -> String {
    let trimmed = meta.quote.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let quoted = trimmed
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let label = meta
        .source_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let comment = meta
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut out = match (meta.source, label) {
        (CitationSource::Artifact, Some(title)) | (_, Some(title)) => {
            format!("Regarding `{title}`:\n{quoted}")
        }
        _ => quoted,
    };
    if let Some(c) = comment {
        out.push_str("\nComment: ");
        out.push_str(c);
    }
    out
}

/// Composes user prompt text with attached text files, citation chips, and context chips.
pub fn compose_prompt(
    body: &str,
    attachments: &[ComposerAttachment],
    chips: &[ComposerContextChip],
) -> String {
    let trimmed = body.trim_start();
    let lower_cmd = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(lower_cmd.as_str(), "/compact" | "/clear") {
        return body.to_owned();
    }
    let mut parts: Vec<String> = Vec::with_capacity(attachments.len() + chips.len() + 1);
    let slash_first = trimmed.starts_with('/');
    if slash_first && !body.is_empty() {
        parts.push(body.to_owned());
    }
    let context = |c: &ComposerContextChip| {
        if let Some(meta) = &c.citation {
            let formatted = format_citation_payload(meta);
            (!formatted.is_empty()).then_some(formatted)
        } else if c.payload.trim().is_empty() {
            None
        } else if c.label.starts_with(LINE_COMMENT_LABEL)
            && let Some((place, comment)) = c.payload.split_once('\n')
        {
            Some(format!("{comment}\n(Comment on `{place}`)"))
        } else {
            Some(format!("{CONTEXT_START}{}]\n{}", c.label, c.payload))
        }
    };
    let (carried, others): (Vec<_>, Vec<_>) = chips.iter().partition(|c| c.is_carried());
    parts.extend(others.into_iter().filter_map(context));
    if !slash_first && !body.is_empty() {
        parts.push(body.to_owned());
    }
    parts.extend(carried.into_iter().filter_map(context));
    let files = attachments.iter().filter(|a| a.image_bytes.is_none());
    parts.extend(files.map(|a| attached_file_part(&a.label, &a.kind, &a.content)));
    parts.join("\n\n")
}
