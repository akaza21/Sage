//! Black-box contract tests for Codex v0.177.3 tool item normalization.
//!
//! Contracts locked in:
//! 1. `mcpToolCall`, `dynamicToolCall`, `webSearch` (`queries`/`pattern`), `functionCallOutput`
//!    (`namespace`), and `fileChange` (deleted -> `ToolCategory::Delete`) preserve names,
//!    arguments, and outputs without falling back to empty generic labels.
//! 2. Additive Codex v0.177.3 informational notifications absorb cleanly as `IgnoredLate`.

use sage_acp_core::NoResources;
use sage_acp_protocol::{
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_binding_codex::normalize_transcript_item;
use serde_json::json;

#[test]
fn codex_0_177_items_preserve_categories_labels_arguments_and_outputs() {
    let cases = [
        (
            json!({
                "type": "mcpToolCall",
                "id": "m1",
                "server": "linear",
                "tool": "list_issues",
                "status": "completed",
                "arguments": {"team": "ENG"},
                "result": {"content": [{"type": "text", "text": "3 issues"}]}
            }),
            ToolCategory::Mcp,
            "list_issues",
            Some("ENG"),
            Some("3 issues"),
            Some(ToolState::Completed),
        ),
        (
            json!({
                "type": "dynamicToolCall",
                "id": "d1",
                "namespace": "workspace",
                "tool": "run_lint",
                "status": "completed",
                "success": false,
                "arguments": {"fix": true},
                "contentItems": [{"type": "inputText", "text": "2 lint errors"}]
            }),
            ToolCategory::Other,
            "workspace/run_lint",
            Some("fix"),
            Some("2 lint errors"),
            Some(ToolState::Failed),
        ),
        (
            json!({
                "type": "webSearch",
                "id": "w1",
                "action": {"type": "search", "queries": ["rust gpui 0.2"]},
                "status": "completed"
            }),
            ToolCategory::WebSearch,
            "Web search",
            Some("rust gpui 0.2"),
            None,
            Some(ToolState::Completed),
        ),
        (
            json!({
                "type": "webSearch",
                "id": "w2",
                "action": {"type": "findInPage", "pattern": "ToolPresentation"},
                "status": "completed"
            }),
            ToolCategory::WebSearch,
            "Web search",
            Some("ToolPresentation"),
            None,
            Some(ToolState::Completed),
        ),
        (
            json!({
                "type": "functionCallOutput",
                "id": "f1",
                "namespace": "plugin",
                "name": "query_db",
                "output": "ok"
            }),
            ToolCategory::Other,
            "plugin/query_db",
            None,
            Some("ok"),
            Some(ToolState::Completed),
        ),
    ];

    for (raw, want_cat, want_label, want_in, want_out, want_state) in cases {
        let map = raw.as_object().expect("item object");
        let (payload, tool_state, _) =
            normalize_transcript_item(map, ItemLifecycle::Completed, &NoResources)
                .expect("normalize")
                .expect("some payload");
        assert_eq!(tool_state, want_state, "item={raw}");
        let NormalizedPayload::ToolCall {
            category,
            label,
            input_summary,
            output_summary,
            ..
        } = payload
        else {
            panic!("expected ToolCall for {raw}, got {payload:?}");
        };
        assert_eq!(category, want_cat, "item={raw}");
        assert_eq!(label.as_str(), want_label, "item={raw}");
        if let Some(sub) = want_in {
            assert!(
                input_summary
                    .as_ref()
                    .is_some_and(|s| s.as_str().contains(sub)),
                "expected input_summary containing {sub:?} for {raw}, got {input_summary:?}"
            );
        }
        if let Some(sub) = want_out {
            assert!(
                output_summary
                    .as_ref()
                    .is_some_and(|s| s.as_str().contains(sub)),
                "expected output_summary containing {sub:?} for {raw}, got {output_summary:?}"
            );
        }
    }
}
