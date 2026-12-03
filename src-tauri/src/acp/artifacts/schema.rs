use sage_db::artifacts::{MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES};
use serde_json::{Value, json};

pub fn artifact_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_create_artifact",
            "description": "Create a local Sage artifact (markdown, Mermaid diagram, or HTML). Call sage_create_artifact instead of inline ASCII diagrams or long multi-section Markdown; draft outlines with [Section placeholder] lines and fill live via sage_patch_artifact.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Optional slug id (1..=64 ASCII alnum/'-'/'_'); reusing adds a version."
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Single-line title (max {MAX_TITLE_BYTES} B).")
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["markdown", "diagram", "html"],
                        "description": "markdown (docs/plans), diagram (Mermaid), or html (sandboxed preview)."
                    },
                    "content": {
                        "type": "string",
                        "description": format!("UTF-8 payload (max {MAX_CONTENT_BYTES} B).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("1-sentence card summary (max {MAX_SUMMARY_BYTES} B).")
                    },
                    "actionable": {
                        "type": "boolean",
                        "description": "True for executable plans to show a Proceed button."
                    },
                    "open": {
                        "type": "boolean",
                        "description": "Auto-open in right pane (default true)."
                    }
                },
                "required": ["title", "kind", "content", "summary"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_update_artifact",
            "description": "Create version v+1 of an existing artifact in this chat, preserving prior versions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing artifact id." },
                    "content": {
                        "type": "string",
                        "description": format!("Updated UTF-8 payload (max {MAX_CONTENT_BYTES} B).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Optional 1-sentence summary (max {MAX_SUMMARY_BYTES} B).")
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Optional title (max {MAX_TITLE_BYTES} B).")
                    },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Annotation ids to mark resolved."
                    }
                },
                "required": ["id", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_patch_artifact",
            "description": "Patch an existing artifact live via find+replace (e.g. a [Section placeholder]) and/or append.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing artifact id." },
                    "find": { "type": "string", "description": "Exact existing text to replace." },
                    "replace": { "type": "string", "description": "Replacement text for find." },
                    "append": { "type": "string", "description": "Text to append at end." },
                    "summary": { "type": "string", "description": format!("Optional summary (max {MAX_SUMMARY_BYTES} B).") },
                    "title": { "type": "string", "description": format!("Optional title (max {MAX_TITLE_BYTES} B).") },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Annotation ids to mark resolved."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_read_artifact",
            "description": "Read an artifact version's content and unresolved user highlight annotations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "version": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Optional version (default latest)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_list_artifacts",
            "description": "List artifacts in this chat with current versions and unresolved annotation counts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}
