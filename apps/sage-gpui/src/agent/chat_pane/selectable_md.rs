//! Public facade for pane-isolated selectable Markdown (`ActiveSelectionScope`,
//! `SelectableMarkdown`, Markdown preprocessing, and Find range helpers).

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
