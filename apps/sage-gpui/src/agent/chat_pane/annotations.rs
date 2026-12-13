//! Domain-modeled text highlight annotations for Artifact Preview and Chat Transcripts.
//!
//! Owns the bounded `AnnotationStore` state machine (`Open`/`Resolved`, `Edit`, `Delete`),
//! viewport-clamped selection popover (`popover`), voice-enabled comment composer (`composer`),
//! and collapsible Comments drawer + structured Markdown feedback formatter (`panel`).

#[path = "annotation_composer.rs"]
pub mod composer;
#[path = "annotation_panel.rs"]
pub mod panel;
#[path = "annotation_popover.rs"]
pub mod popover;
#[path = "annotation_voice_strip.rs"]
pub mod voice_strip;

use gpui::{App, Entity};
use sage_core::artifacts::ArtifactAnnotation;

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

pub use self::composer::{
    AnnotationComposerCallbacks, AnnotationComposerView, render_annotation_voice_strip,
};
pub use self::panel::{
    AnnotationPanelCallbacks, AnnotationPanelProps, compose_annotations_feedback,
    compose_transcript_quotes_feedback, render_annotation_panel,
};
pub use self::popover::{
    ClampedPopoverPos, SELECTION_POPOVER_HEIGHT, SELECTION_POPOVER_WIDTH,
    SelectionPopoverCallbacks, clamp_selection_popover, render_selection_popover,
};

pub const MAX_ANNOTATIONS_PER_TARGET: usize = 64;
pub const MAX_ANNOTATION_QUOTE_BYTES: usize = 1024;
pub const MAX_ANNOTATION_ANCHOR_BYTES: usize = 256;
pub const MAX_ANNOTATION_COMMENT_BYTES: usize = 2048;

/// Surface from which a text selection originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionSource {
    ArtifactPreview,
    ChatTranscript,
}

/// Anchored text selection captured from Artifact Preview or Chat Transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionAnchor {
    pub source: SelectionSource,
    pub target_id: String,
    pub quote: String,
    pub anchor_label: String,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

/// Lifecycle state of an annotation note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationStatus {
    Open,
    Resolved,
}

/// Single highlight-anchored annotation on an artifact or transcript turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationItem {
    pub id: String,
    pub target_id: String,
    pub source: SelectionSource,
    pub version: Option<u64>,
    pub quote: String,
    pub anchor: String,
    pub comment: String,
    pub status: AnnotationStatus,
    pub created_at_ms: i64,
    pub resolved_at_ms: Option<i64>,
}

impl AnnotationItem {
    pub const fn is_resolved(&self) -> bool {
        matches!(self.status, AnnotationStatus::Resolved)
    }

    /// Converts a persisted `sage_core::artifacts::ArtifactAnnotation` row into an `AnnotationItem`.
    pub fn from_db_record(row: &ArtifactAnnotation) -> Self {
        Self {
            id: row.id.clone(),
            target_id: row.artifact_id.clone(),
            source: SelectionSource::ArtifactPreview,
            version: u64::try_from(row.version).ok(),
            quote: row.quote.clone(),
            anchor: row.anchor.clone(),
            comment: row.comment.clone(),
            status: if row.resolved {
                AnnotationStatus::Resolved
            } else {
                AnnotationStatus::Open
            },
            created_at_ms: row.created_at,
            resolved_at_ms: row.resolved_at,
        }
    }
}

/// Bounded in-memory annotation store supporting deterministic `Add`, `Edit`, `Resolve`, `Reopen`,
/// and `Delete` transitions (mirroring or staging over `artifacts.db`).
#[derive(Debug, Clone, Default)]
pub struct AnnotationStore {
    items: Vec<AnnotationItem>,
    next_seq: u64,
}

/// Input payload for creating a new annotation inside `AnnotationStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAnnotation {
    pub target_id: String,
    pub source: SelectionSource,
    pub version: Option<u64>,
    pub quote: String,
    pub anchor: String,
    pub comment: String,
    pub now_ms: i64,
}

impl AnnotationStore {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_seq: 1,
        }
    }

    pub fn from_db_annotations(rows: &[ArtifactAnnotation]) -> Self {
        let items: Vec<AnnotationItem> = rows.iter().map(AnnotationItem::from_db_record).collect();
        let max_suffix = items
            .iter()
            .filter_map(|i| i.id.strip_prefix("ann-")?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        let next_seq = max_suffix.max(items.len() as u64).saturating_add(1);
        Self { items, next_seq }
    }

    /// Adds a bounded annotation for `input.target_id`. Rejects empty quotes/comments or cap overflow.
    pub fn add(&mut self, input: NewAnnotation) -> Result<AnnotationItem, &'static str> {
        let quote = sanitize_bounded_multiline(&input.quote, MAX_ANNOTATION_QUOTE_BYTES);
        if quote.trim().is_empty() {
            return Err("Select text to annotate first.");
        }
        let comment = sanitize_bounded_multiline(&input.comment, MAX_ANNOTATION_COMMENT_BYTES);
        if comment.trim().is_empty() {
            return Err("Enter or dictate a comment before saving.");
        }
        let target_count = self
            .items
            .iter()
            .filter(|i| i.target_id == input.target_id)
            .count();
        if target_count >= MAX_ANNOTATIONS_PER_TARGET {
            return Err("Annotation limit reached for this item (max 64).");
        }
        let anchor = sanitize_bounded_single_line(&input.anchor, MAX_ANNOTATION_ANCHOR_BYTES);
        let id = format!("ann-{}", self.next_seq);
        self.next_seq = self.next_seq.saturating_add(1);
        let item = AnnotationItem {
            id,
            target_id: input.target_id,
            source: input.source,
            version: input.version,
            quote,
            anchor,
            comment,
            status: AnnotationStatus::Open,
            created_at_ms: input.now_ms,
            resolved_at_ms: None,
        };
        self.items.push(item.clone());
        Ok(item)
    }

    /// Transitions an annotation from `Open` to `Resolved` (idempotent if already resolved).
    pub fn resolve(&mut self, id: &str, now_ms: i64) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        if item.status != AnnotationStatus::Resolved {
            item.status = AnnotationStatus::Resolved;
            item.resolved_at_ms = Some(now_ms);
        }
        true
    }

    /// Transitions an annotation from `Resolved` back to `Open` (idempotent if already open).
    pub fn reopen(&mut self, id: &str) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        item.status = AnnotationStatus::Open;
        item.resolved_at_ms = None;
        true
    }

    /// Toggles between `Open` and `Resolved`, returning the resulting status.
    pub fn toggle_resolved(&mut self, id: &str, now_ms: i64) -> Option<AnnotationStatus> {
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        match item.status {
            AnnotationStatus::Open => {
                item.status = AnnotationStatus::Resolved;
                item.resolved_at_ms = Some(now_ms);
            }
            AnnotationStatus::Resolved => {
                item.status = AnnotationStatus::Open;
                item.resolved_at_ms = None;
            }
        }
        Some(item.status)
    }

    /// Edits an existing annotation's comment body. Rejects blank text.
    pub fn edit_comment(&mut self, id: &str, new_comment: String) -> Result<bool, &'static str> {
        let cleaned = sanitize_bounded_multiline(&new_comment, MAX_ANNOTATION_COMMENT_BYTES);
        if cleaned.trim().is_empty() {
            return Err("Comment cannot be empty.");
        }
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return Ok(false);
        };
        item.comment = cleaned;
        Ok(true)
    }

    /// Permanently removes an annotation by ID.
    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }

    pub fn get(&self, id: &str) -> Option<&AnnotationItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Returns annotations for `target_id` with open items first, then resolved, ordered by time.
    pub fn items_for(&self, target_id: &str) -> Vec<&AnnotationItem> {
        let mut out: Vec<&AnnotationItem> = self
            .items
            .iter()
            .filter(|i| i.target_id == target_id)
            .collect();
        out.sort_by_key(|i| (i.is_resolved(), i.created_at_ms));
        out
    }

    /// Returns only open annotations for `target_id` in chronological order.
    pub fn open_items_for(&self, target_id: &str) -> Vec<&AnnotationItem> {
        let mut out: Vec<&AnnotationItem> = self
            .items
            .iter()
            .filter(|i| i.target_id == target_id && !i.is_resolved())
            .collect();
        out.sort_by_key(|i| i.created_at_ms);
        out
    }

    /// Returns `(open_count, resolved_count)` for `target_id`.
    pub fn counts_for(&self, target_id: &str) -> (usize, usize) {
        let mut open = 0usize;
        let mut resolved = 0usize;
        for item in self.items.iter().filter(|i| i.target_id == target_id) {
            if item.is_resolved() {
                resolved += 1;
            } else {
                open += 1;
            }
        }
        (open, resolved)
    }
}

/// Truncates a quoted highlight cleanly for a compact 2-line preview with ellipsis.
pub fn truncate_quote_preview(quote: &str, max_chars: usize) -> String {
    let collapsed = quote
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let prefix: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        format!("{prefix}…")
    }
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
        Some(label) => format!("Regarding `{label}`:\n{quoted}\n\n"),
        None => format!("{quoted}\n\n"),
    }
}

/// Inserts a quoted highlight directly into the active chat's Composer draft (`Ask Sage`).
pub fn quote_selection_to_active_composer(
    state: &Entity<WorkbenchState>,
    quote: &str,
    source_label: Option<&str>,
    cx: &mut App,
) {
    let block = format_ask_sage_quote(quote, source_label);
    if block.is_empty() {
        return;
    }
    append_block_to_active_composer(state, block, cx);
}

/// Inserts formatted annotation feedback directly into the active chat's Composer draft.
pub fn send_annotations_feedback_to_active_composer(
    state: &Entity<WorkbenchState>,
    feedback_markdown: String,
    cx: &mut App,
) {
    if feedback_markdown.trim().is_empty() {
        return;
    }
    append_block_to_active_composer(state, feedback_markdown, cx);
}

fn append_block_to_active_composer(state: &Entity<WorkbenchState>, block: String, cx: &mut App) {
    state.update(cx, |s, cx| {
        let key = s
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let next = match s.composer_drafts.get(&key) {
            Some(existing) if !existing.trim().is_empty() => {
                format!("{}\n\n{block}", existing.trim_end())
            }
            _ => block,
        };
        s.composer_drafts.insert(key, next);
        cx.notify();
    });
}

/// Formats recording elapsed seconds cleanly as `M:SS` (e.g. `0:05`, `1:14`).
pub fn format_elapsed_mm_ss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Computes compact pixel bar heights (`3.0..=14.0`) for the 12-bar live RMS waveform.
pub fn annotation_waveform_heights(
    level_bars: &[f32; 12],
    speaking: bool,
    phase_ms: i64,
) -> [f32; 12] {
    let t = (phase_ms.rem_euclid(1_600) as f32) / 1_600.0 * std::f32::consts::TAU;
    let mut out = [3.0f32; 12];
    for (idx, dst) in out.iter_mut().enumerate() {
        let measured = level_bars[idx].clamp(0.0, 1.0);
        let wave = ((t + idx as f32 * 0.55).sin() * 0.5 + 0.5) * if speaking { 0.25 } else { 0.14 };
        let combined = (measured * 0.92 + wave).clamp(0.0, 1.0);
        *dst = (3.0 + combined * 11.0).clamp(3.0, 14.0);
    }
    out
}

fn sanitize_bounded_multiline(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    truncate_utf8_bytes(&cleaned, max_bytes)
}

fn sanitize_bounded_single_line(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    truncate_utf8_bytes(&cleaned, max_bytes)
}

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
