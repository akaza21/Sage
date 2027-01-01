use sage_core::artifacts::{
    ArtifactKind, MAX_ARTIFACT_ID_BYTES, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES,
    MAX_VERSIONS_PER_ARTIFACT,
};
use sage_core::widget_spec::WIDGET_SCHEMA_SUMMARY;
use serde_json::{Value, json};

pub const ARTIFACT_SERVER_INSTRUCTIONS: &str = "Sage local Artifact tools. Prefer kind 'widget' (native GPUI JSON, <= 256 KiB) for interactive KPI dashboards (select/slider/toggle/search local filters), 7 chart types (bar/line/area/pie/radar/candlestick/sankey), virtualized tables, tabs, checklists, and composer actions. Use 'mermaid' or 'svg' for architecture, flow, sequence, ER, state, or UI diagrams instead of ASCII/Unicode boxes, and 'markdown', 'csv', 'code', 'image', 'audio', or 'video' for structured deliverables; reserve 'html' for bespoke offline JS/Canvas prototypes using --sage-* CSS tokens (--sage-bg, --sage-surface, --sage-fg, --sage-muted, --sage-border, --sage-accent, --sage-success, --sage-warning, --sage-danger, --sage-chart-1..6, --sage-radius, --sage-font-sans, --sage-font-mono), optional local offline helpers (zero external CDNs, connect-src 'none'), and the guarded window.sage / MCP Apps (2026-01-26) bridge (getTheme, onTheme, onUpdate, stagePrompt, exportFile). Example HTML snippet: `<link rel=\"stylesheet\" href=\"/_sage/lib/sage-ui.css\"><script src=\"/_sage/lib/preact-htm.min.js\"></script><script src=\"/_sage/lib/sage-charts.min.js\"></script><div id=\"app\"></div><script>const App=()=>{const[n,setN]=useState(1);const r=useRef(null);useEffect(()=>{SageCharts.bar(r.current,{labels:['Q1','Q2'],values:[n,n+2]});},[n]);return html`<div class=\"sage-card\"><div class=\"sage-kpi\">${n}</div><button class=\"sage-btn\" onclick=${()=>setN(n+1)}>+</button><div ref=${r}></div></div>`;};render(html`<${App}/>`,document.getElementById('app'));</script>`. Use sage_publish_file_artifact to publish workspace files (PNG, JPEG, WebP, GIF, SVG, CSV, HTML, Markdown, code, audio, or video) as versioned artifacts without base64-encoding binary data. Always supply a stable kebab-case artifact_id (e.g. 'auth-flow', 'q4-dashboard') and update existing artifacts in place with sage_patch_artifact (prefer edits: [{find, replace}]) or sage_update_artifact (passing resolved_annotation_ids). Call sage_list_artifacts / sage_read_artifact to inspect IDs and user annotations.";

pub fn artifact_mcp_tools() -> Vec<Value> {
    let text = |description: &str| json!({"type": "string", "description": description});
    let existing_id = text("Existing artifact id.");
    let id_alias = text("Alias for artifact_id.");
    let title = text(&format!("Artifact title (max {MAX_TITLE_BYTES} B)."));
    let summary = text(&format!(
        "Optional 1-line summary (max {MAX_SUMMARY_BYTES} B)."
    ));
    let content = text(&format!(
        "UTF-8 artifact payload (max {MAX_CONTENT_BYTES} B). {WIDGET_SCHEMA_SUMMARY}"
    ));
    let resolved = json!({"type": "array", "items": {"type": "string"}, "description": "Optional user annotation ids addressed by this revision."});
    let edits = json!({
        "type": "array",
        "description": "Ordered exact find+replace hunks applied sequentially.",
        "items": {"type": "object", "required": ["find", "replace"], "additionalProperties": false, "properties": {"find": text("Exact text to replace."), "replace": text("Replacement text.")}}
    });
    let writes = json!({"destructiveHint": false, "openWorldHint": false});
    let reads = json!({"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false});
    let slug_desc = format!(
        "Stable kebab-case slug id (1..={MAX_ARTIFACT_ID_BYTES} alnum/'-'/'_', e.g. 'auth-flow'); reusing same id + kind creates vN+1."
    );
    let kind_prop = json!({"type": "string", "enum": ArtifactKind::ALL_NAMES, "description": "Use 'widget' for native dashboards/charts/tables/checklists, 'mermaid'/'svg' for diagrams, or 'markdown'/'csv'/'code'/'html'/'image'/'audio'/'video'."});
    let ver_prop = json!({"type": "integer", "minimum": 1, "maximum": MAX_VERSIONS_PER_ARTIFACT, "description": "Optional historical version (default latest)."});
    vec![
        tool(
            "sage_create_artifact",
            "Create or upsert a rich local artifact in Sage's Artifact pane. Prefer kind 'widget' for native KPI dashboards/charts/tables/tabs/checklists and 'mermaid', 'svg', or 'html' for diagrams instead of ASCII boxes. Reusing the same artifact_id and kind creates vN+1.",
            &writes,
            json!({"artifact_id": text(&slug_desc), "id": id_alias, "title": title, "kind": kind_prop, "language": text("Optional language tag for code artifacts (e.g. rust, typescript, sql)."), "content": content, "summary": summary, "actionable": {"type": "boolean", "description": "Mark executable plans as actionable."}, "open": {"type": "boolean", "description": "Open artifact in the right pane (default true)."}}),
            &["artifact_id", "title", "kind", "content"],
        ),
        tool(
            "sage_update_artifact",
            "Publish the next immutable version (vN+1) of an existing chat artifact, preserving all earlier versions.",
            &writes,
            json!({"artifact_id": existing_id, "id": id_alias, "content": content, "title": title, "summary": summary, "resolved_annotation_ids": resolved}),
            &["artifact_id", "content"],
        ),
        tool(
            "sage_patch_artifact",
            "Incrementally patch an existing chat artifact via multi-hunk edits ([{find, replace}]), find+replace, and/or append to produce vN+1.",
            &writes,
            json!({"artifact_id": existing_id, "id": id_alias, "edits": edits, "find": text("Exact text to replace."), "replace": text("Replacement text."), "append": text("Text to append."), "title": title, "summary": summary, "resolved_annotation_ids": resolved}),
            &["artifact_id"],
        ),
        tool(
            "sage_publish_file_artifact",
            "Publish a workspace file (PNG, JPEG, WebP, GIF, SVG, CSV, HTML, Markdown, code, MP4/WebM/MOV, MP3/WAV/OGG/FLAC) into a versioned local Sage artifact without base64-encoding binary files.",
            &writes,
            json!({"artifact_id": text(&slug_desc), "id": id_alias, "workspace_path": text("Workspace-relative path (or '<root_id>:<rel>' for multi-root projects)."), "title": title, "kind": kind_prop, "summary": summary, "open": {"type": "boolean", "description": "Open artifact in the right pane (default true)."}}),
            &["artifact_id", "workspace_path"],
        ),
        tool(
            "sage_list_artifacts",
            "List all artifacts in this chat with ids, version numbers, and unresolved user annotation counts.",
            &reads,
            json!({}),
            &[],
        ),
        tool(
            "sage_read_artifact",
            "Read an artifact's content, version history, and unresolved user highlight annotations.",
            &reads,
            json!({"artifact_id": existing_id, "id": id_alias, "version": ver_prop}),
            &["artifact_id"],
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
