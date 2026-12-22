//! Public facade for pane-isolated selectable Markdown (`ActiveSelectionScope`,
//! `SelectableMarkdown`, persistent annotation marks, Markdown preprocessing, and Find range
//! helpers).

pub(crate) use super::annotations::marks::slice_marks_for_segment_with_counts;
pub use super::annotations::marks::{
    ANNOTATION_MARK_SCHEME, AnnotationMark, AnnotationMarkClick, AnnotationMarkKind,
    AnnotationMarks, annotation_mark_ranges, count_prose_matches, format_selection_anchor,
    link_annotation_marks, link_annotation_marks_with_spans, mark_index_from_url,
    occurrence_from_anchor, occurrence_index_for_range, slice_marks_for_segment,
    transcript_block_key,
};
pub use super::find_registry::{count_text_view_find_matches, find_case_insensitive_ranges};
pub use super::md_preprocess::{
    ParsedPlanChecklist, PlanStepKind, escape_markdown_inline, format_plan_checklist_markdown,
    parse_plan_checklist_markdown, preprocess_chat_markdown,
};
pub use super::md_view::SelectableMarkdown;
pub use super::selection_scope::{
    ActiveSelectionScope, ChatScopeSlot, SelectionCapture, SelectionCaptureCallback,
    SelectionScope, scope_container,
};
