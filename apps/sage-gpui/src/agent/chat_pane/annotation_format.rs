//! Structured Markdown feedback formatters and composer citation chip staging helpers.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity};

use super::AnnotationItem;
use super::marks::{
    AnnotationMark, AnnotationMarkClick, AnnotationMarkKind, AnnotationMarks, transcript_block_key,
};
pub use crate::state::format_citation_payload;
use crate::state::{CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, WorkbenchState};

/// Per-message/segment Blue highlight marks lookup so transcript citations only paint the
/// exact message block they originated from, with O(1) `None` fast path for unmarked blocks.
#[derive(Clone, Default)]
pub struct ScopedAnnotationMarks {
    by_block: HashMap<String, AnnotationMarks>,
}

impl ScopedAnnotationMarks {
    pub fn from_map(by_block: HashMap<String, AnnotationMarks>) -> Self {
        Self { by_block }
    }

    pub fn is_empty(&self) -> bool {
        self.by_block.is_empty()
    }

    pub fn for_block(&self, item_id: &str, seg_idx: usize) -> Option<&AnnotationMarks> {
        if self.by_block.is_empty() {
            return None;
        }
        let key = transcript_block_key(item_id, seg_idx);
        self.by_block.get(&key)
    }

    /// Projects staged `CitationSource::Transcript` chips for `chat_key` plus any active
    /// pending comment selection into per-block Blue `AnnotationMarks`. Returns `None` in O(1)
    /// when no marks exist so normal streaming renders incur zero mark-scan overhead.
    pub fn for_transcript(
        state: &WorkbenchState,
        chat_key: &str,
        pending_highlight: Option<&(String, String, usize)>,
        on_click: AnnotationMarkClick,
    ) -> Option<Self> {
        let mut grouped: HashMap<String, Vec<AnnotationMark>> = HashMap::new();
        for chip in state.context_chips_for(chat_key) {
            let Some(meta) = chip.citation.as_ref() else {
                continue;
            };
            if meta.source != CitationSource::Transcript {
                continue;
            }
            let Some(block_key) = meta.message_id.as_ref() else {
                continue;
            };
            let comment = meta
                .comment
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .unwrap_or("Quoted in composer")
                .to_owned();
            grouped
                .entry(block_key.clone())
                .or_default()
                .push(AnnotationMark {
                    id: chip.id.clone(),
                    quote: meta.quote.clone(),
                    comment,
                    meta: "Citation".to_owned(),
                    occurrence: meta.occurrence,
                    kind: AnnotationMarkKind::TranscriptCitation,
                });
        }
        if let Some((block_key, quote, occurrence)) = pending_highlight {
            grouped
                .entry(block_key.clone())
                .or_default()
                .push(AnnotationMark {
                    id: "__pending__".to_owned(),
                    quote: quote.clone(),
                    comment: "Adding comment…".to_owned(),
                    meta: "Selected text".to_owned(),
                    occurrence: *occurrence,
                    kind: AnnotationMarkKind::PendingHighlight,
                });
        }
        if grouped.is_empty() {
            return None;
        }
        let by_block = grouped
            .into_iter()
            .map(|(k, marks)| {
                (
                    k,
                    AnnotationMarks {
                        marks: Arc::new(marks),
                        on_click: Arc::clone(&on_click),
                    },
                )
            })
            .collect();
        Some(Self { by_block })
    }

    /// Resolves live anchor coordinates when re-opening a transcript citation chip for editing:
    /// tracks exact scroll delta while the cited text remains inside the viewport, or falls back
    /// near the composer when scrolled away so the card never opens at stale coordinates.
    pub fn resolve_edit_anchor(
        anchor_pos: Option<(f32, f32)>,
        anchor_scroll_y: Option<f32>,
        cur_scroll_y: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> ((f32, f32), Option<f32>) {
        if let Some(((ax, ay), saved_y)) = anchor_pos.zip(anchor_scroll_y) {
            let live_y = ay + (cur_scroll_y - saved_y);
            if live_y >= 24.0 && live_y <= viewport_h - 24.0 {
                return ((ax, live_y), Some(cur_scroll_y));
            }
        }
        ((viewport_w * 0.5, (viewport_h - 16.0).max(80.0)), None)
    }

    /// Builds a `ComposerCitationMeta` for a transcript selection capture.
    pub fn transcript_meta(
        quote: String,
        comment: Option<String>,
        message_id: Option<String>,
        occurrence: usize,
        anchor_pos: (f32, f32),
        scroll_y: f32,
    ) -> ComposerCitationMeta {
        ComposerCitationMeta {
            source: CitationSource::Transcript,
            quote,
            comment,
            source_label: None,
            message_id,
            artifact_id: None,
            occurrence,
            anchor_pos: Some(anchor_pos),
            anchor_scroll_y: Some(scroll_y),
        }
    }

    /// Returns live Y position for an open floating comment card, or `None` once its highlighted
    /// text scrolls out of the visible viewport.
    pub fn live_popover_y(
        anchor_y: f32,
        opened_scroll_y: Option<f32>,
        cur_scroll_y: f32,
        viewport_h: f32,
    ) -> Option<f32> {
        match opened_scroll_y {
            Some(open_y) => {
                let y = anchor_y + (cur_scroll_y - open_y);
                (y >= 8.0 && y <= viewport_h - 8.0).then_some(y)
            }
            None => Some(anchor_y),
        }
    }

    pub fn pane_viewport_size(bounds: gpui::Bounds<gpui::Pixels>) -> (f32, f32) {
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if bw > 20.0 && bh > 20.0 {
            (bw, bh)
        } else {
            (640.0, 480.0)
        }
    }

    pub fn transcript_anchor(
        chat_key: String,
        quote: String,
        ax: f32,
        ay: f32,
    ) -> super::TextSelectionAnchor {
        super::TextSelectionAnchor {
            source: super::SelectionSource::ChatTranscript,
            target_id: chat_key,
            quote,
            anchor_label: "Transcript".to_owned(),
            anchor_x: ax,
            anchor_y: ay,
        }
    }
}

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
