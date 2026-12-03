use sage_db::artifacts::{MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES};
use serde_json::{Value, json};

pub fn artifact_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_create_artifact",
            "description": "Create a local rich artifact in Sage (markdown document/plan, mermaid diagram, or self-contained HTML interactive view). ALWAYS call sage_create_artifact instead of printing ASCII/Unicode box diagrams, raw flowchart art, or long multi-section walls of Markdown/plan text inline in chat replies. For long documents, you can draft an outline with [Section placeholder] lines immediately using a stable id, then fill each section live via sage_patch_artifact or sage_update_artifact.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Optional stable artifact slug id (1..=64 chars: ASCII letters, digits, '-' or '_'). Omit to generate a UUID. Supplying an existing id of the same kind adds a new immutable version."
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Short descriptive single-line title (max {MAX_TITLE_BYTES} bytes).")
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["markdown", "diagram", "html"],
                        "description": "Artifact format: 'markdown' for rich plans/reports/docs, 'diagram' for Mermaid syntax graphs (flowchart/sequence/state/class/er/architecture), 'html' for self-contained sandboxed interactive previews."
                    },
                    "content": {
                        "type": "string",
                        "description": format!("Full UTF-8 artifact payload (max {MAX_CONTENT_BYTES} bytes / 512 KiB).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Concise 1-sentence summary shown on the compact chat card (max {MAX_SUMMARY_BYTES} bytes).")
                    },
                    "actionable": {
                        "type": "boolean",
                        "description": "Set true for executable implementation plans so Sage shows a Proceed button on the card."
                    },
                    "open": {
                        "type": "boolean",
                        "description": "Auto-open in the right artifact pane (defaults to true)."
                    }
                },
                "required": ["title", "kind", "content", "summary"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_update_artifact",
            "description": "Create a new immutable version (v+1) of an existing Sage artifact in the current chat. Preserves earlier versions for diffing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing artifact id." },
                    "content": {
                        "type": "string",
                        "description": format!("Complete updated artifact payload (max {MAX_CONTENT_BYTES} bytes).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Optional updated 1-sentence summary (max {MAX_SUMMARY_BYTES} bytes).")
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Optional updated title (max {MAX_TITLE_BYTES} bytes).")
                    },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional annotation ids addressed by this update to mark resolved."
                    }
                },
                "required": ["id", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_patch_artifact",
            "description": "Incrementally patch an existing Sage artifact in real time without resending the full document. Replace an exact substring (e.g. a [Section placeholder] line) using find+replace and/or append content to the end; saves a new immutable version and highlights the live edit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing artifact id." },
                    "find": { "type": "string", "description": "Exact existing text or placeholder line to replace." },
                    "replace": { "type": "string", "description": "Replacement text for 'find'." },
                    "append": { "type": "string", "description": "Optional text to append to the end of the artifact." },
                    "summary": { "type": "string", "description": format!("Optional updated 1-sentence summary (max {MAX_SUMMARY_BYTES} bytes).") },
                    "title": { "type": "string", "description": format!("Optional updated title (max {MAX_TITLE_BYTES} bytes).") },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional annotation ids addressed by this patch to mark resolved."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_read_artifact",
            "description": "Read a Sage artifact's latest (or requested) version content AND all unresolved user highlight annotations so you can address review feedback.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "version": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Optional specific version number (defaults to latest)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_list_artifacts",
            "description": "List all artifacts stored in the current chat, including current version numbers and unresolved user annotation counts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}
