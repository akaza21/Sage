use sage_core::artifacts::{ArtifactKind, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES};
use sage_core::widget_spec::WIDGET_SCHEMA_SUMMARY;
use serde_json::{Value, json};

pub fn artifact_mcp_tools() -> Vec<Value> {
    let text = |description: &str| json!({"type": "string", "description": description});
    let id = text("Artifact id.");
    let title = text(&format!("Title (max {MAX_TITLE_BYTES} B)."));
    let summary = text(&format!("Summary (max {MAX_SUMMARY_BYTES} B)."));
    let content = text(&format!(
        "UTF-8 body (max {MAX_CONTENT_BYTES} B). {WIDGET_SCHEMA_SUMMARY}"
    ));
    let resolved = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "Annotation ids to resolve."
    });
    let writes = json!({"destructiveHint": false, "openWorldHint": false});
    let reads = json!({"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false});
    vec![
        tool(
            "sage_create_artifact",
            "Create a rich local Sage artifact (markdown, mermaid, svg, html, csv, code, image, audio, video, widget). Prefer kind 'widget' for native KPI dashboards/charts/tables/checklists and 'mermaid', 'svg', or 'html' for diagrams instead of ASCII text boxes.",
            &writes,
            json!({
                "id": text("Slug id (1..=64 alnum/'-'/'_'); reusing adds version."),
                "title": title,
                "kind": {
                    "type": "string",
                    "enum": ArtifactKind::ALL_NAMES,
                    "description": "Artifact format kind."
                },
                "language": text("Optional language tag for code artifacts (e.g. rust, typescript, sql)."),
                "content": content,
                "summary": text(&format!("Optional 1-line summary (max {MAX_SUMMARY_BYTES} B).")),
                "actionable": {
                    "type": "boolean",
                    "description": "Show Proceed button for executable plans."
                },
                "open": {
                    "type": "boolean",
                    "description": "Open in right pane (default true)."
                }
            }),
            &["title", "kind", "content"],
        ),
        tool(
            "sage_update_artifact",
            "Create version v+1 of an artifact, keeping prior versions.",
            &writes,
            json!({
                "id": id,
                "content": content,
                "summary": summary,
                "title": title,
                "resolvedAnnotationIds": resolved
            }),
            &["id", "content"],
        ),
        tool(
            "sage_patch_artifact",
            "Patch artifact via find+replace and/or append.",
            &writes,
            json!({
                "id": id,
                "find": text("Exact text to replace."),
                "replace": text("Replacement text."),
                "append": text("Text to append."),
                "summary": summary,
                "title": title,
                "resolvedAnnotationIds": resolved
            }),
            &["id"],
        ),
        tool(
            "sage_read_artifact",
            "Read an artifact version and unresolved annotations.",
            &reads,
            json!({
                "id": id,
                "version": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Version (default latest)." }
            }),
            &["id"],
        ),
        tool(
            "sage_list_artifacts",
            "List chat artifacts with versions and unresolved annotation counts.",
            &reads,
            json!({}),
            &[],
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    annotations: &Value,
    properties: Value,
    required: &[&str],
) -> Value {
    let mut schema = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema["additionalProperties"] = json!(false);
    json!({
        "name": name,
        "description": description,
        "annotations": annotations,
        "inputSchema": schema
    })
}
