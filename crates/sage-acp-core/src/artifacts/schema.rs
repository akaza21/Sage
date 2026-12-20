use sage_core::artifacts::{ArtifactKind, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES};
use sage_core::widget_spec::WIDGET_SCHEMA_SUMMARY;
use serde_json::{Value, json};

pub fn artifact_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_create_artifact",
            "description": "Create a rich local Sage artifact (markdown, mermaid, svg, html, csv, code, image, audio, video, widget). Prefer kind 'widget' for native KPI dashboards/charts/tables/checklists and 'mermaid', 'svg', or 'html' for diagrams instead of ASCII text boxes.",
            "annotations": {
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Slug id (1..=64 alnum/'-'/'_'); reusing adds version."
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Title (max {MAX_TITLE_BYTES} B).")
                    },
                    "kind": {
                        "type": "string",
                        "enum": ArtifactKind::ALL_NAMES,
                        "description": "Artifact format kind."
                    },
                    "language": {
                        "type": "string",
                        "description": "Optional language tag for code artifacts (e.g. rust, typescript, sql)."
                    },
                    "content": {
                        "type": "string",
                        "description": format!("UTF-8 body (max {MAX_CONTENT_BYTES} B). {WIDGET_SCHEMA_SUMMARY}")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Optional 1-line summary (max {MAX_SUMMARY_BYTES} B).")
                    },
                    "actionable": {
                        "type": "boolean",
                        "description": "Show Proceed button for executable plans."
                    },
                    "open": {
                        "type": "boolean",
                        "description": "Open in right pane (default true)."
                    }
                },
                "required": ["title", "kind", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_update_artifact",
            "description": "Create version v+1 of an artifact, keeping prior versions.",
            "annotations": {
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "content": {
                        "type": "string",
                        "description": format!("UTF-8 body (max {MAX_CONTENT_BYTES} B). {WIDGET_SCHEMA_SUMMARY}")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Summary (max {MAX_SUMMARY_BYTES} B).")
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Title (max {MAX_TITLE_BYTES} B).")
                    },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Annotation ids to resolve."
                    }
                },
                "required": ["id", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_patch_artifact",
            "description": "Patch artifact via find+replace and/or append.",
            "annotations": {
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "find": { "type": "string", "description": "Exact text to replace." },
                    "replace": { "type": "string", "description": "Replacement text." },
                    "append": { "type": "string", "description": "Text to append." },
                    "summary": { "type": "string", "description": format!("Summary (max {MAX_SUMMARY_BYTES} B).") },
                    "title": { "type": "string", "description": format!("Title (max {MAX_TITLE_BYTES} B).") },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Annotation ids to resolve."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_read_artifact",
            "description": "Read an artifact version and unresolved annotations.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "version": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Version (default latest)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_list_artifacts",
            "description": "List chat artifacts with versions and unresolved annotation counts.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}
