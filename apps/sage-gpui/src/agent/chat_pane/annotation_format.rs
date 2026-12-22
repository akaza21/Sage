//! Structured Markdown feedback formatters and composer citation chip staging helpers.

use gpui::{App, Entity};

use super::AnnotationItem;
pub use crate::state::format_citation_payload;
use crate::state::{ComposerCitationMeta, DRAFT_CHAT_KEY, WorkbenchState};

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

/// Stages a highlighted quote (and optional comment) as a compact Citation Chip in the target
/// chat's composer without mutating `composer_drafts`.
pub fn stage_citation_chip_in_composer(
    state: &Entity<WorkbenchState>,
    chat_key: Option<&str>,
    meta: ComposerCitationMeta,
    cx: &mut App,
) -> Option<String> {
    state.update(cx, |s, cx| {
        let key = chat_key
            .map(str::to_owned)
            .or_else(|| s.active_chat_id.clone())
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        s.upsert_citation_chip(&key, meta, cx)
    })
}

/// Idempotently stages an artifact's `feedback_markdown` as a compact deduped context chip
/// keyed by `art-feedback:<artifact_id>` instead of pasting a raw Markdown wall into the draft.
///
/// Returns `false` when unchanged or rejected by chip capacity limits.
pub fn stage_annotations_feedback_in_composer(
    state: &Entity<WorkbenchState>,
    artifact_id: &str,
    artifact_title: &str,
    open_count: usize,
    feedback_markdown: String,
    cx: &mut App,
) -> bool {
    let trimmed = feedback_markdown.trim();
    if trimmed.is_empty() {
        return false;
    }
    let title = match artifact_title.trim() {
        "" => "Artifact",
        t => t,
    };
    let label = if open_count > 0 {
        let noun = if open_count == 1 {
            "comment"
        } else {
            "comments"
        };
        format!("{title} ({open_count} {noun})")
    } else {
        format!("{title} feedback")
    };
    let details: Vec<String> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(6)
        .map(str::to_owned)
        .collect();
    let dedupe_key = format!("art-feedback:{artifact_id}");
    state.update(cx, |s, cx| {
        let key = s
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        s.upsert_deduped_context_chip(&key, dedupe_key, label, trimmed.to_owned(), details, cx)
    })
}
