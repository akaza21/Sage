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
fn pi_tool_execution_lifecycle_emits_artifact_stream_and_clears_on_turn_end() {
    let mut runtime = fixture_runtime(91);
    runtime.translator.bridge_tools = true;
    let capability = RecordingArtifacts::new(Some("# Spec\n\n[Summary placeholder]\n\n## Done"));
    runtime.set_artifact_capability(Arc::clone(&capability) as Arc<dyn ArtifactCapability>);
    ready(&mut runtime);
    running(&mut runtime);

    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_start",
                "toolCallId": "pi-create-1",
                "toolName": "sage_create_artifact",
                "args": {
                    "id": "pi-spec",
                    "title": "Pi Spec",
                    "kind": "markdown",
                    "content": "# Spec\n\n[Summary placeholder]\n\n## Done",
                    "summary": "Initial spec"
                }
            })),
            &Mapper,
        )
        .expect("create start");
    let created = capability.take_events();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].artifact_id, "pi-spec");
    assert_eq!(created[0].tool_call_id, "pi-create-1");
    assert_eq!(created[0].title.as_deref(), Some("Pi Spec"));
    assert_eq!(
        created[0].content,
        "# Spec\n\n[Summary placeholder]\n\n## Done"
    );
    assert!(created[0].streaming);

    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_end",
                "toolCallId": "pi-create-1",
                "toolName": "sage_create_artifact",
                "result": { "content": [{ "type": "text", "text": "{}" }] },
                "isError": false
            })),
            &Mapper,
        )
        .expect("create end");

    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_start",
                "toolCallId": "pi-patch-1",
                "toolName": "sage_patch_artifact",
                "args": {
                    "id": "pi-spec",
                    "find": "[Summary placeholder]",
                    "replace": "Pi streams live artifact previews.",
                    "summary": "Filled summary"
                }
            })),
            &Mapper,
        )
        .expect("patch start");
    let patched = capability.take_events();
    assert_eq!(patched.len(), 1);
    assert_eq!(patched[0].artifact_id, "pi-spec");
    assert_eq!(patched[0].tool_call_id, "pi-patch-1");
    assert!(
        patched[0]
            .content
            .contains("Pi streams live artifact previews.")
    );
    assert_eq!(
        patched[0].active_block_text.as_deref(),
        Some("Pi streams live artifact previews.")
    );
    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_end",
                "toolCallId": "pi-patch-1",
                "toolName": "sage_patch_artifact",
                "result": { "content": [{ "type": "text", "text": "{}" }] },
                "isError": false
            })),
            &Mapper,
        )
        .expect("patch end");

    // Fill all 4 concurrent slots without ending them, then end the turn.
    for index in 0..4 {
        runtime
            .ingest(
                &frame(json!({
                    "type": "tool_execution_start",
                    "toolCallId": format!("pi-open-{index}"),
                    "toolName": "sage_update_artifact",
                    "args": {
                        "id": format!("doc-{index}"),
                        "content": format!("Draft {index}")
                    }
                })),
                &Mapper,
            )
            .expect("open update start");
    }
    let _ = capability.take_events();

    runtime
        .ingest(
            &frame(json!({"type": "agent_end", "messages": []})),
            &Mapper,
        )
        .expect("agent end");
    runtime
        .ingest(&frame(json!({"type": "agent_settled"})), &Mapper)
        .expect("agent settled");

    // Start a second turn and verify cleared tracker emits for a new artifact call.
    let prompt = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Second Pi turn").expect("prompt"),
            client_message_id: RequiredText::new("client", "client-pi-2").expect("client"),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .expect("second prompt");
    let value = deliver(&mut runtime, prompt);
    runtime
        .ingest(&response(&value, Value::Null), &Mapper)
        .expect("second prompt response");
    runtime
        .ingest(&frame(json!({"type": "agent_start"})), &Mapper)
        .expect("second agent start");
    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_start",
                "toolCallId": "pi-turn2-1",
                "toolName": "sage_create_artifact",
                "args": {
                    "id": "pi-turn2-doc",
                    "title": "Turn 2 Doc",
                    "kind": "markdown",
                    "content": "# Turn 2",
                    "summary": "After clear"
                }
            })),
            &Mapper,
        )
        .expect("turn 2 create start");
    let turn2 = capability.take_events();
    assert_eq!(turn2.len(), 1);
    assert_eq!(turn2[0].artifact_id, "pi-turn2-doc");
    assert_eq!(turn2[0].content, "# Turn 2");
}

#[test]
fn pi_toolcall_streaming_deltas_emit_live_previews_without_duplicate_on_execution_start() {
    let mut runtime = fixture_runtime(92);
    runtime.translator.bridge_tools = true;
    let capability = RecordingArtifacts::new(None);
    runtime.set_artifact_capability(Arc::clone(&capability) as Arc<dyn ArtifactCapability>);
    ready(&mut runtime);
    running(&mut runtime);

    runtime
        .ingest(&frame(json!({"type": "message_start"})), &Mapper)
        .expect("message start");
    runtime
        .ingest(
            &frame(json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "toolcall_start",
                    "contentIndex": 1,
                    "partial": {
                        "content": [
                            { "type": "text", "text": "Drafting" },
                            { "type": "toolCall", "id": "pi-stream-1", "name": "sage_create_artifact", "arguments": {} }
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .expect("toolcall start");
    runtime
        .ingest(
            &frame(json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "toolcall_delta",
                    "contentIndex": 1,
                    "delta": r##"{"id":"live-doc","title":"Live","kind":"markdown","content":"# Hello"##
                }
            })),
            &Mapper,
        )
        .expect("toolcall delta 1");
    runtime
        .ingest(
            &frame(json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "toolcall_delta",
                    "contentIndex": 1,
                    "delta": r##" world","summary":"Live draft"}"##
                }
            })),
            &Mapper,
        )
        .expect("toolcall delta 2");
    runtime
        .ingest(
            &frame(json!({
                "type": "message_update",
                "assistantMessageEvent": {
                    "type": "toolcall_end",
                    "contentIndex": 1,
                    "toolCall": {
                        "type": "toolCall",
                        "id": "pi-stream-1",
                        "name": "sage_create_artifact",
                        "arguments": {
                            "id": "live-doc",
                            "title": "Live",
                            "kind": "markdown",
                            "content": "# Hello world",
                            "summary": "Live draft"
                        }
                    }
                }
            })),
            &Mapper,
        )
        .expect("toolcall end");

    let streamed = capability.take_events();
    assert!(!streamed.is_empty());
    let last = streamed.last().unwrap();
    assert_eq!(last.artifact_id, "live-doc");
    assert_eq!(last.tool_call_id, "pi-stream-1");
    assert_eq!(last.content, "# Hello world");

    // Subsequent tool_execution_start for the same call does not emit a duplicate preview.
    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_start",
                "toolCallId": "pi-stream-1",
                "toolName": "sage_create_artifact",
                "args": {
                    "id": "live-doc",
                    "title": "Live",
                    "kind": "markdown",
                    "content": "# Hello world",
                    "summary": "Live draft"
                }
            })),
            &Mapper,
        )
        .expect("execution start");
    assert!(capability.take_events().is_empty());

    runtime
        .ingest(
            &frame(json!({
                "type": "tool_execution_end",
                "toolCallId": "pi-stream-1",
                "toolName": "sage_create_artifact",
                "result": { "content": [{ "type": "text", "text": "{}" }] },
                "isError": false
            })),
            &Mapper,
        )
        .expect("execution end");
}

#[test]
fn pi_blocks_artifact_stream_when_bridge_disabled_or_read_only_artifact_tool() {
    let mut blocked = fixture_runtime(93);
    let blocked_cap = RecordingArtifacts::new(None);
    blocked.set_artifact_capability(Arc::clone(&blocked_cap) as Arc<dyn ArtifactCapability>);
    ready(&mut blocked);
    running(&mut blocked);
    blocked
        .ingest(
            &frame(json!({
                "type": "tool_execution_start",
                "toolCallId": "pi-blocked-1",
                "toolName": "sage_create_artifact",
                "args": {
                    "id": "blocked-doc",
                    "title": "Blocked",
                    "kind": "markdown",
                    "content": "# Should not stream",
                    "summary": "Blocked without bridge"
                }
            })),
            &Mapper,
        )
        .expect("authority blocked");
    assert!(blocked_cap.take_events().is_empty());

    let mut runtime = fixture_runtime(94);
    runtime.translator.bridge_tools = true;
    let cap = RecordingArtifacts::new(None);
    runtime.set_artifact_capability(Arc::clone(&cap) as Arc<dyn ArtifactCapability>);
    ready(&mut runtime);
    running(&mut runtime);
    for (id, tool, args) in [
        ("pi-read-1", "sage_read_artifact", json!({"id": "doc-1"})),
        ("pi-list-1", "sage_list_artifacts", json!({})),
    ] {
        runtime
            .ingest(
                &frame(json!({
                    "type": "tool_execution_start",
                    "toolCallId": id,
                    "toolName": tool,
                    "args": args
                })),
                &Mapper,
            )
            .expect("read-only artifact tool start");
    }
    assert!(cap.take_events().is_empty());
}
