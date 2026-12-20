//! Pure structured Markdown feedback formatters for artifact and transcript annotations.

use gpui::{App, Entity};

use super::AnnotationItem;
use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

fn push_quoted_comment(out: &mut String, item: &AnnotationItem) {
    for line in item.quote.trim().lines() {
        out.push_str(&format!("> {line}\n"));
    }
    out.push_str(&format!("Comment: {}\n", item.comment.trim()));
}

/// Composes crisp structured Markdown feedback for open artifact annotations, matching Sage's
/// `artifactAnnotationContext` conventions with quoted anchors and annotation IDs.
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_annotations_feedback(
    artifact_title: &str,
    annotations: &[AnnotationItem],
) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let title = match artifact_title.trim() {
        "" => "Artifact",
        t => t,
    };
    let noun = if open.len() == 1 {
        "annotation"
    } else {
        "annotations"
    };
    let mut out = format!(
        "Review feedback on \"{title}\" ({} open {noun}):\n",
        open.len()
    );
    for (idx, item) in open.iter().enumerate() {
        let anchor = item.anchor.trim();
        let mut meta = Vec::new();
        if let Some(v) = item.version {
            let v_tag = format!("v{v}");
            let has_ver = anchor
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|tok| tok == v_tag);
            if !has_ver {
                meta.push(v_tag);
            }
        }
        if !anchor.is_empty() {
            meta.push(anchor.to_owned());
        }
        if !item.id.trim().is_empty() {
            meta.push(format!("id={}", item.id.trim()));
        }
        let tag = if meta.is_empty() {
            String::new()
        } else {
            format!(" [{}]", meta.join(" · "))
        };
        out.push_str(&format!("\n{}.{tag}\n", idx + 1));
        push_quoted_comment(&mut out, item);
    }
    out.push_str("\nPlease address these annotations and update the artifact accordingly.");
    out
}

/// Composes structured Markdown context for chat transcript quote annotations (`Annotation 1..N`).
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_transcript_quotes_feedback(annotations: &[AnnotationItem]) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let mut out = String::from("Referenced transcript annotations:\n");
    for (idx, item) in open.iter().enumerate() {
        let suffix = match item.anchor.trim() {
            "" => String::new(),
            a => format!(" ({a})"),
        };
        out.push_str(&format!("\nAnnotation {}{suffix}:\n", idx + 1));
        push_quoted_comment(&mut out, item);
    }
    out
}

/// Formats an exact highlighted selection as a Markdown blockquote ready for `Ask Sage`.
pub fn format_ask_sage_quote(quote: &str, source_label: Option<&str>) -> String {
    let trimmed = quote.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let quoted = trimmed
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    match source_label.map(str::trim).filter(|s| !s.is_empty()) {
        None => format!("{quoted}\n\n"),
        Some(label) => format!("Regarding `{label}`:\n{quoted}\n\n"),
    }
}

fn append_block_to_active_composer(state: &Entity<WorkbenchState>, block: String, cx: &mut App) {
    if block.trim().is_empty() {
        return;
    }
    state.update(cx, |s, cx| {
        let key = s
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let existing = s
            .composer_drafts
            .get(&key)
            .map(String::as_str)
            .unwrap_or("");
        let next = if !existing.trim().is_empty() {
            format!("{}\n\n{block}", existing.trim_end())
        } else {
            block
        };
        s.composer_drafts.insert(key, next);
        cx.notify();
    });
}

/// Inserts a quoted highlight directly into the active chat's Composer draft (`Ask Sage`),
/// preserving its trailing blank line so the user types below the blockquote.
pub fn quote_selection_to_active_composer(
    state: &Entity<WorkbenchState>,
    quote: &str,
    source_label: Option<&str>,
    cx: &mut App,
) {
    let block = format_ask_sage_quote(quote, source_label);
    append_block_to_active_composer(state, block, cx);
}

/// Inserts formatted annotation feedback directly into the active chat's Composer draft.
pub fn send_annotations_feedback_to_active_composer(
    state: &Entity<WorkbenchState>,
    feedback_markdown: String,
    cx: &mut App,
) {
    append_block_to_active_composer(state, feedback_markdown, cx);
}

/// Idempotently stages an artifact's `feedback_markdown` in the active chat's Composer draft:
/// returns `false` when `prev_block` (or this exact feedback block) is already staged unchanged,
/// replaces `prev_block` in place when updated, or appends once otherwise.
pub fn stage_annotations_feedback_in_composer(
    state: &Entity<WorkbenchState>,
    prev_block: Option<&str>,
    feedback_markdown: String,
    cx: &mut App,
) -> bool {
    let trimmed = feedback_markdown.trim();
    if trimmed.is_empty() {
        return false;
    }
    state.update(cx, |s, cx| {
        let key = s
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let existing = s
            .composer_drafts
            .get(&key)
            .map(String::as_str)
            .unwrap_or("");
        let prev = prev_block.map(str::trim).filter(|p| !p.is_empty());
        if prev == Some(trimmed) && existing.contains(trimmed) {
            return false;
        }
        let next = if let Some(prev) = prev.filter(|p| existing.contains(p)) {
            existing.replacen(prev, trimmed, 1)
        } else if existing.contains(trimmed) {
            return false;
        } else if !existing.trim().is_empty() {
            format!("{}\n\n{trimmed}", existing.trim_end())
        } else {
            trimmed.to_owned()
        };
        s.composer_drafts.insert(key, next);
        cx.notify();
        true
    })
}
