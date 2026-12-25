//! Public facade for pane-isolated selectable Markdown (`ActiveSelectionScope`,
//! `SelectableMarkdown`, persistent annotation marks, Markdown preprocessing, and Find range
//! helpers).

pub use super::annotations::marks::{
    AnnotationMark, AnnotationMarks, count_quote, format_selection_anchor, link_annotation_marks,
    mark_ranges, occurrence_from_anchor, occurrence_index_for_range, slice_marks_for_segment,
};
pub use super::find_registry::{count_text_view_find_matches, find_case_insensitive_ranges};
pub use super::md_preprocess::{
    ParsedPlanChecklist, PlanStepKind, escape_markdown_inline, format_plan_checklist_markdown,
    parse_plan_checklist_markdown, preprocess_chat_markdown,
};
pub(crate) use super::md_view::FindHighlight;
pub use super::md_view::SelectableMarkdown;
pub use super::selection_scope::{
    ActiveSelectionScope, ChatScopeSlot, SelectionCapture, SelectionCaptureCallback,
    SelectionScope, scope_container,
};
