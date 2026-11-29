use sage_db::artifacts::{ArtifactStore, CreateAnnotationInput, MAX_CONTENT_BYTES};
use serde_json::json;

use super::mcp_tools::{artifact_mcp_tools, execute_artifact_tool, is_artifact_tool};
use super::{ARTIFACT_TOOL_NAMES, ArtifactToolError};

#[test]
fn exposes_all_four_tools_with_anti_ascii_instruction() {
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
    assert_eq!(
        create["inputSchema"]["required"],
        json!(["title", "kind", "content", "summary"])
    );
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
