use std::sync::{Arc, Mutex};

use crate::acp::artifacts::{ArtifactCapability, ArtifactStreamEventV1, ArtifactToolError};

use super::*;

struct RecordingArtifacts {
    latest: Mutex<Option<String>>,
    events: Mutex<Vec<ArtifactStreamEventV1>>,
}

impl RecordingArtifacts {
    fn new(latest: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            latest: Mutex::new(latest.map(str::to_owned)),
            events: Mutex::new(Vec::new()),
        })
    }

    fn take_events(&self) -> Vec<ArtifactStreamEventV1> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl ArtifactCapability for RecordingArtifacts {
    fn call(&self, _tool_name: &str, _arguments: Value) -> Result<Value, ArtifactToolError> {
        Ok(json!({}))
    }

    fn emit_stream(&self, event: ArtifactStreamEventV1) {
        self.events.lock().unwrap().push(event);
    }

    fn read_latest_content(&self, _artifact_id: &str) -> Option<String> {
        self.latest.lock().unwrap().clone()
    }
}

#[test]
fn codex_mcp_create_and_patch_artifact_emit_live_stream_and_clear_on_turn_end() {
    let mut runtime = fixture_runtime();
    let capability = RecordingArtifacts::new(Some("# Plan\n\n[Intro placeholder]\n\n## End"));
    runtime
        .mcp
        .set_artifact_capability(Arc::clone(&capability) as Arc<dyn ArtifactCapability>);
    ready(&mut runtime);
    running_turn(&mut runtime);

    runtime
        .ingest(
            &frame(json!({
                "method": "item/started",
                "params": {
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "mcpToolCall",
                        "id": "mcp-create-1",
                        "server": "sage-browser",
                        "tool": "sage_create_artifact",
                        "status": "inProgress",
                        "arguments": {
                            "id": "plan-doc",
                            "title": "Architecture Plan",
                            "kind": "markdown",
                            "content": "# Plan\n\n[Intro placeholder]\n\n## End",
                            "summary": "Initial outline"
                        },
                        "result": null,
                        "error": null
                    }
                }
            })),
            &Mapper,
        )
        .expect("create item started");

    let created = capability.take_events();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].artifact_id, "plan-doc");
    assert_eq!(created[0].tool_call_id, "mcp-create-1");
    assert_eq!(created[0].title.as_deref(), Some("Architecture Plan"));
    assert_eq!(
        created[0].content,
        "# Plan\n\n[Intro placeholder]\n\n## End"
    );
    assert!(created[0].streaming);

    // Completing with the same arguments finishes cleanly without double-emitting.
    runtime
        .ingest(
            &frame(json!({
                "method": "item/completed",
                "params": {
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "mcpToolCall",
                        "id": "mcp-create-1",
                        "server": "sage-browser",
                        "tool": "sage_create_artifact",
                        "status": "completed",
                        "arguments": {
                            "id": "plan-doc",
                            "title": "Architecture Plan",
                            "kind": "markdown",
                            "content": "# Plan\n\n[Intro placeholder]\n\n## End",
                            "summary": "Initial outline"
                        },
                        "result": { "content": [{ "type": "text", "text": "{}" }] },
                        "error": null
                    }
                }
            })),
            &Mapper,
        )
        .expect("create item completed");
    assert!(capability.take_events().is_empty());

    // Patching emits a live patched preview with active block excerpt.
    runtime
        .ingest(
            &frame(json!({
                "method": "item/started",
                "params": {
                    "threadId": "thread-1",
                    "turnId": "turn-1",
                    "item": {
                        "type": "mcpToolCall",
                        "id": "mcp-patch-1",
                        "server": "sage-browser",
                        "tool": "sage_patch_artifact",
                        "status": "inProgress",
                        "arguments": {
                            "id": "plan-doc",
                            "find": "[Intro placeholder]",
                            "replace": "Codex streams artifact previews live.",
                            "summary": "Filled intro"
                        },
                        "result": null,
                        "error": null
                    }
                }
            })),
            &Mapper,
        )
        .expect("patch item started");
    let patched = capability.take_events();
    assert_eq!(patched.len(), 1);
    assert_eq!(patched[0].artifact_id, "plan-doc");
    assert_eq!(patched[0].tool_call_id, "mcp-patch-1");
    assert!(
        patched[0]
            .content
            .contains("Codex streams artifact previews live.")
    );
    assert_eq!(
        patched[0].active_block_text.as_deref(),
        Some("Codex streams artifact previews live.")
    );

    // Leave 4 unfinished artifact streams open and finish the turn to verify clear().
    for index in 0..4 {
        runtime
            .ingest(
                &frame(json!({
                    "method": "item/started",
                    "params": {
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "item": {
                            "type": "mcpToolCall",
                            "id": format!("mcp-unfinished-{index}"),
                            "server": "sage-browser",
                            "tool": "sage_update_artifact",
                            "status": "inProgress",
                            "arguments": {
                                "id": format!("doc-{index}"),
                                "content": format!("Draft {index}")
                            },
                            "result": null,
                            "error": null
                        }
                    }
                })),
                &Mapper,
            )
            .expect("unfinished update started");
    }
    let _ = capability.take_events();

    runtime
        .ingest(
            &frame(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": { "id": "turn-1", "status": "completed", "error": null }
                }
            })),
            &Mapper,
        )
        .expect("turn completed");

    // Start a second turn and verify cleared slots accept a new live artifact stream.
    let egress = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Second turn").expect("prompt"),
            client_message_id: RequiredText::new("client", "client-2").expect("client"),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .expect("second prompt");
    let prompt_id = request_id(&egress);
    runtime
        .ingest(
            &frame(json!({"id": prompt_id, "result": {"turn": {"id": "turn-2"}}})),
            &Mapper,
        )
        .expect("second prompt response");
    runtime
        .ingest(
            &frame(json!({
                "method": "turn/started",
                "params": { "threadId": "thread-1", "turn": { "id": "turn-2", "status": "inProgress" } }
            })),
            &Mapper,
        )
        .expect("second turn started");
    runtime
        .ingest(
            &frame(json!({
                "method": "item/started",
                "params": {
                    "threadId": "thread-1",
                    "turnId": "turn-2",
                    "item": {
                        "type": "mcpToolCall",
                        "id": "mcp-turn2-1",
                        "server": "sage-browser",
                        "tool": "sage_create_artifact",
                        "status": "inProgress",
                        "arguments": {
                            "id": "turn-2-doc",
                            "title": "Second Plan",
                            "kind": "markdown",
                            "content": "# Turn 2",
                            "summary": "Fresh slot after turn clear"
                        },
                        "result": null,
                        "error": null
                    }
                }
            })),
            &Mapper,
        )
        .expect("second turn artifact started");
    let turn2 = capability.take_events();
    assert_eq!(turn2.len(), 1);
    assert_eq!(turn2[0].artifact_id, "turn-2-doc");
    assert_eq!(turn2[0].content, "# Turn 2");
}

#[test]
fn codex_ignores_non_artifact_or_foreign_server_mcp_calls_for_artifact_stream() {
    let mut runtime = fixture_runtime();
    let capability = RecordingArtifacts::new(None);
    runtime
        .mcp
        .set_artifact_capability(Arc::clone(&capability) as Arc<dyn ArtifactCapability>);
    ready(&mut runtime);
    running_turn(&mut runtime);

    for (id, server, tool, args) in [
        (
            "mcp-other-server",
            "docs",
            "sage_create_artifact",
            json!({"id": "x", "title": "T", "kind": "markdown", "content": "# X", "summary": "S"}),
        ),
        (
            "mcp-read",
            "sage-browser",
            "sage_read_artifact",
            json!({"id": "x"}),
        ),
        ("mcp-list", "sage-browser", "sage_list_artifacts", json!({})),
    ] {
        runtime
            .ingest(
                &frame(json!({
                    "method": "item/started",
                    "params": {
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "item": {
                            "type": "mcpToolCall",
                            "id": id,
                            "server": server,
                            "tool": tool,
                            "status": "inProgress",
                            "arguments": args,
                            "result": null,
                            "error": null
                        }
                    }
                })),
                &Mapper,
            )
            .expect("mcp item started");
    }

    // Foreign thread frame is rejected and must not emit stream events.
    assert!(
        runtime
            .ingest(
                &frame(json!({
                    "method": "item/started",
                    "params": {
                        "threadId": "foreign-thread",
                        "turnId": "turn-1",
                        "item": {
                            "type": "mcpToolCall",
                            "id": "mcp-foreign",
                            "server": "sage-browser",
                            "tool": "sage_create_artifact",
                            "status": "inProgress",
                            "arguments": {"id": "x", "title": "T", "kind": "markdown", "content": "# Foreign", "summary": "S"},
                            "result": null,
                            "error": null
                        }
                    }
                })),
                &Mapper,
            )
            .is_err()
    );

    assert!(capability.take_events().is_empty());
}
