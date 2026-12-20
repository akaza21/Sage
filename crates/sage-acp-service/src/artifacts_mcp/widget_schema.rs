//! Concise `kind: "widget"` schema & agent instructions for `sage-artifacts` MCP.
//! Kept separate from `mcp.rs` so concurrent artifact MCP edits merge cleanly.

use sage_core::artifacts::MAX_CONTENT_BYTES;
use sage_core::widget_spec::MAX_WIDGET_JSON_BYTES;

pub(super) const WIDGET_SERVER_INSTRUCTION: &str = "Prefer kind 'widget' (native zero-Chromium GPUI JSON, <= 128 KiB) for KPI dashboards, bar/line/area/pie charts, sortable tables, tabs, checklists, and guarded action buttons; reserve 'html' for bespoke JS/Canvas prototypes.";

pub(super) fn create_artifact_kind_enum() -> [&'static str; 10] {
    [
        "markdown", "mermaid", "svg", "html", "csv", "code", "image", "audio", "video", "widget",
    ]
}

pub(super) fn create_artifact_content_description() -> String {
    format!(
        "UTF-8 artifact payload (max {MAX_CONTENT_BYTES} B; for kind='widget' strict JSON <= {MAX_WIDGET_JSON_BYTES} B with {{\"title\"?,\"subtitle\"?,\"root\":{{\"type\":\"stack|grid|card|tabs|divider|kpi|progress|badge|text|table|chart|checklist|action_button\",...}}}})."
    )
}
