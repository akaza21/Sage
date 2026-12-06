use std::sync::Mutex;

use sage_db::artifacts::{ArtifactStore, CreateAnnotationInput, MAX_CONTENT_BYTES};
use serde_json::{Value, json};

use super::mcp_tools::{artifact_mcp_tools, execute_artifact_tool, is_artifact_tool};
use super::partial_json::{
    canonical_artifact_tool_name, extract_active_block_excerpt, extract_partial_json_bool,
    extract_partial_json_string,
};
use super::service::harness_label_for_binding;
use super::{ArtifactCapability, ArtifactStreamEventV1, ArtifactStreamTracker, ArtifactToolError};
use crate::acp::core::host_tools::ARTIFACT_TOOL_NAMES;

#[test]
fn exposes_all_five_tools_with_anti_ascii_and_patch_instructions() {
    let tools = artifact_mcp_tools();
    assert_eq!(tools.len(), ARTIFACT_TOOL_NAMES.len());
    for name in ARTIFACT_TOOL_NAMES {
        assert!(is_artifact_tool(name));
        assert!(tools.iter().any(|t| t["name"] == name));
    }
    let create = tools
        .iter()
        .find(|t| t["name"] == "sage_create_artifact")
        .unwrap();
    let desc = create["description"].as_str().unwrap();
    assert!(desc.contains("ASCII"));
    assert!(desc.contains("sage_create_artifact"));
    assert!(desc.contains("sage_patch_artifact"));
    assert_eq!(
        create["inputSchema"]["required"],
        json!(["title", "kind", "content", "summary"])
    );
    let patch = tools
        .iter()
        .find(|t| t["name"] == "sage_patch_artifact")
        .unwrap();
    assert_eq!(patch["inputSchema"]["required"], json!(["id"]));

    for read_only in ["sage_read_artifact", "sage_list_artifacts"] {
        let tool = tools.iter().find(|t| t["name"] == read_only).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(true));
        assert_eq!(tool["annotations"]["destructiveHint"], json!(false));
        assert_eq!(tool["annotations"]["openWorldHint"], json!(false));
    }
    for mutating in [
        "sage_create_artifact",
        "sage_update_artifact",
        "sage_patch_artifact",
    ] {
        let tool = tools.iter().find(|t| t["name"] == mutating).unwrap();
        assert_ne!(tool["annotations"]["readOnlyHint"], json!(true));
        assert_eq!(tool["annotations"]["destructiveHint"], json!(false));
        assert_eq!(tool["annotations"]["openWorldHint"], json!(false));
    }
}

#[test]
fn executes_create_update_read_with_unresolved_annotations_and_list() {
    let store = ArtifactStore::open_in_memory().unwrap();

    let (created, mutation) = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        Some("t1".into()),
        "sage_create_artifact",
        json!({
            "id": "plan-doc",
            "title": "Implementation Plan",
            "kind": "markdown",
            "content": "# Step 1\nDo X.",
            "summary": "Initial architecture plan",
            "actionable": true
        }),
    )
    .unwrap();
    assert_eq!(created["version"], 1);
    assert_eq!(created["open"], true);
    assert_eq!(created["actionable"], true);
    assert!(mutation.unwrap().is_new);

    store
        .create_annotation(&CreateAnnotationInput {
            id: "note-1".into(),
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: "plan-doc".into(),
            version: Some(1),
            quote: "Do X.".into(),
            anchor: "section:step-1".into(),
            comment: "Split X into A and B.".into(),
            now_ms: 100,
        })
        .unwrap();

    let (read, read_mutation) = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        None,
        "sage_read_artifact",
        json!({ "id": "plan-doc" }),
    )
    .unwrap();
    assert!(read_mutation.is_none());
    assert_eq!(read["content"], "# Step 1\nDo X.");
    assert_eq!(read["unresolvedAnnotations"].as_array().unwrap().len(), 1);
    assert_eq!(
        read["unresolvedAnnotations"][0]["comment"],
        "Split X into A and B."
    );

    let (updated, update_mutation) = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        Some("t2".into()),
        "sage_update_artifact",
        json!({
            "id": "plan-doc",
            "content": "# Step 1\nDo A and B.",
            "summary": "Split X into A and B"
        }),
    )
    .unwrap();
    assert_eq!(updated["version"], 2);
    assert!(!update_mutation.unwrap().is_new);

    let (listed, _) =
        execute_artifact_tool(&store, "p1", "c1", None, "sage_list_artifacts", json!({})).unwrap();
    assert_eq!(listed["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(listed["artifacts"][0]["version"], 2);
    assert_eq!(listed["artifacts"][0]["unresolvedAnnotationCount"], 1);

    let oversized = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        None,
        "sage_update_artifact",
        json!({
            "id": "plan-doc",
            "content": "a".repeat(MAX_CONTENT_BYTES + 1)
        }),
    );
    assert!(matches!(oversized, Err(ArtifactToolError::Capacity(_))));
}

#[test]
fn patches_artifact_incrementally_and_reports_active_section_focus() {
    let store = ArtifactStore::open_in_memory().unwrap();
    execute_artifact_tool(
        &store,
        "p1",
        "c1",
        Some("t1".into()),
        "sage_create_artifact",
        json!({
            "id": "editorial-spec",
            "title": "Editorial Spec",
            "kind": "markdown",
            "content": "# Editorial Spec\n\n## Summary\n[Section placeholder]\n\n## Details\n[Details placeholder]",
            "summary": "Initial outline"
        }),
    )
    .unwrap();

    let (patched, mutation) = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        Some("t1".into()),
        "sage_patch_artifact",
        json!({
            "id": "editorial-spec",
            "find": "[Section placeholder]",
            "replace": "Live streaming renders sections as they arrive.",
            "summary": "Filled Summary section"
        }),
    )
    .unwrap();
    assert_eq!(patched["version"], 2);
    let event = mutation.unwrap();
    assert!(!event.is_new);
    assert_eq!(
        event.active_block_text.as_deref(),
        Some("Live streaming renders sections as they arrive.")
    );
    assert!(event.active_section_offset.unwrap() > 0);

    let (appended, append_event) = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        Some("t1".into()),
        "sage_patch_artifact",
        json!({
            "id": "editorial-spec",
            "append": "\n## Next Steps\nShip across all harnesses."
        }),
    )
    .unwrap();
    assert_eq!(appended["version"], 3);
    assert_eq!(
        append_event.unwrap().active_block_text.as_deref(),
        Some("Ship across all harnesses.")
    );

    let missing = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        None,
        "sage_patch_artifact",
        json!({
            "id": "editorial-spec",
            "find": "Non-existent line",
            "replace": "Oops"
        }),
    );
    assert!(matches!(missing, Err(ArtifactToolError::InvalidParams(_))));

    let empty_req = execute_artifact_tool(
        &store,
        "p1",
        "c1",
        None,
        "sage_patch_artifact",
        json!({ "id": "editorial-spec" }),
    );
    assert!(matches!(
        empty_req,
        Err(ArtifactToolError::InvalidParams(_))
    ));
}

struct RecordingCapability {
    latest: Option<String>,
    events: Mutex<Vec<ArtifactStreamEventV1>>,
}

impl ArtifactCapability for RecordingCapability {
    fn call(&self, _tool_name: &str, _arguments: Value) -> Result<Value, ArtifactToolError> {
        Ok(json!({}))
    }

    fn emit_stream(&self, event: ArtifactStreamEventV1) {
        self.events.lock().unwrap().push(event);
    }

    fn read_latest_content(&self, _artifact_id: &str) -> Option<String> {
        self.latest.clone()
    }
}

#[test]
fn extracts_partial_json_fields_and_streams_create_and_patch_previews() {
    let raw = r##"{"id":"doc-1","title":"Live Doc","kind":"markdown","open":true,"content":"# Heading\nFirst line with \"quotes\" and \u2014 dash"##;
    assert_eq!(
        extract_partial_json_string(raw, "id").as_deref(),
        Some("doc-1")
    );
    assert_eq!(
        extract_partial_json_string(raw, "title").as_deref(),
        Some("Live Doc")
    );
    assert_eq!(extract_partial_json_bool(raw, "open"), Some(true));
    assert_eq!(
        extract_partial_json_string(raw, "content").as_deref(),
        Some("# Heading\nFirst line with \"quotes\" and \u{2014} dash")
    );
    assert_eq!(
        canonical_artifact_tool_name("mcp__sage-browser__sage_patch_artifact"),
        Some("sage_patch_artifact")
    );
    assert_eq!(
        canonical_artifact_tool_name("mcp_sage-browser_sage_create_artifact"),
        Some("sage_create_artifact")
    );
    assert_eq!(
        canonical_artifact_tool_name("mcp_sage-browser_sage_patch_artifact"),
        Some("sage_patch_artifact")
    );
    assert_eq!(
        canonical_artifact_tool_name("mcp_sage-browser_sage_update_artifact"),
        Some("sage_update_artifact")
    );
    assert_eq!(
        extract_active_block_excerpt("# Title\n\nParagraph text", 15).as_deref(),
        Some("Paragraph text")
    );
    assert_eq!(harness_label_for_binding("claude-sdk"), "Claude");
    assert_eq!(harness_label_for_binding("codex"), "Codex");
    assert_eq!(harness_label_for_binding("pi-native"), "Pi");
    assert_eq!(harness_label_for_binding("opencode"), "OpenCode");
    assert_eq!(harness_label_for_binding("antigravity"), "Antigravity");

    let cap = RecordingCapability {
        latest: Some("# Outline\n\n[Intro placeholder]\n\n## End".into()),
        events: Mutex::new(Vec::new()),
    };
    let mut tracker = ArtifactStreamTracker::default();
    assert!(tracker.start_tool("tu-1", "mcp__sage-browser__sage_patch_artifact"));
    tracker.push_json_delta(
        "tu-1",
        r#"{"id":"doc-1","find":"[Intro placeholder]","replace":"Streaming intro"#,
        Some(&cap),
    );
    tracker.finish_tool("tu-1", Some(&cap));
    let events = cap.events.lock().unwrap();
    assert!(!events.is_empty());
    let last = events.last().unwrap();
    assert_eq!(last.artifact_id, "doc-1");
    assert!(last.content.contains("Streaming intro"));
    assert_eq!(last.active_block_text.as_deref(), Some("Streaming intro"));
}
