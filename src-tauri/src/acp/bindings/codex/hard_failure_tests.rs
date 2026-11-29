use sage_test_support::test_diagnostics::capture_diagnostics;

use crate::acp::bindings::codex::test_identity::{MANAGED_CODEX_HOME, user_agent};
use serde_json::{Value, json};

use crate::acp::transcript_quote::Prompt;
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::{NormalizedPayload, SafeResourceRef, UnavailableResourceReason},
    lifecycle::{ItemLifecycle, ServerRequestState},
};

use super::incoming::{ItemUpdateMode, UNPROJECTED_DIAGNOSTIC};
use super::state::CodexAdapter;
use super::{IncomingEvent, IngressDisposition, ResourceMapper, parse_packet_metadata};

const PACKET_FIXTURE: &[u8] =
    include_bytes!("../../../../testdata/acp/codex/candidate-windows.json");

const UNIMPLEMENTED_SERVER_REQUESTS: [&str; 4] = [
    "account/chatgptAuthTokens/refresh",
    "attestation/generate",
    "applyPatchApproval",
    "execCommandApproval",
];

const UNPROJECTED_NOTIFICATIONS: [&str; 5] = [
    "fs/changed",
    "item/fileChange/outputDelta",
    "item/fileChange/patchUpdated",
    "thread/realtime/started",
    "turn/diff/updated",
];

struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(&self, _: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Foreign)
    }
}

pub(super) fn adapter() -> CodexAdapter {
    let packet = parse_packet_metadata(PACKET_FIXTURE).unwrap();
    CodexAdapter::from_metadata_packet(
        &packet,
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-one").unwrap(),
    )
}

fn initialize_result(id: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "id": id,
        "result": {
            "userAgent": user_agent("sage", "unknown"),
            "codexHome": MANAGED_CODEX_HOME,
            "platformFamily": "windows",
            "platformOs": "windows"
        }
    }))
    .unwrap()
}

pub(super) fn ready(adapter: &mut CodexAdapter) {
    adapter.initialize(900).unwrap();
    adapter.ingest(&initialize_result(900), &Mapper).unwrap();
    adapter.initialized().unwrap();
    adapter
        .start(1, &adapter.project_root(r"C:\repo".into()).unwrap(), None)
        .unwrap();
    adapter
        .ingest(
            br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#,
            &Mapper,
        )
        .unwrap();
}

pub(super) fn running_turn(adapter: &mut CodexAdapter) {
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    let client = RequiredText::new("client", "client-hard-failure").unwrap();
    adapter.prompt(2, &prompt, &client).unwrap();
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
}

pub(super) fn ingest(adapter: &mut CodexAdapter, frame: &Value) -> IngressDisposition {
    adapter
        .ingest(&serde_json::to_vec(frame).unwrap(), &Mapper)
        .unwrap()
}

#[test]
fn unimplemented_server_requests_are_answered_rather_than_tearing_the_runtime_down() {
    let mut adapter = adapter();
    ready(&mut adapter);
    for (offset, method) in UNIMPLEMENTED_SERVER_REQUESTS.iter().enumerate() {
        let id = 9000 + offset as u64;
        let frame = json!({"id": id, "method": method, "params": {}});
        let disposition = adapter
            .ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper)
            .unwrap_or_else(|error| panic!("{method} must not tear the runtime down: {error}"));
        let IngressDisposition::Events(events) = disposition else {
            panic!("{method} must answer the caller");
        };
        let [IncomingEvent::HostToolReply { bytes }] = events.as_slice() else {
            panic!("{method} must produce exactly one wire reply");
        };
        let reply: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(reply["id"], json!(id), "{method} must correlate its reply");
        assert_eq!(reply["error"]["code"], json!(-32601), "{method}");
        assert!(reply.get("result").is_none(), "{method} did not succeed");
        assert!(
            !reply["error"]["message"].as_str().unwrap().is_empty(),
            "{method} must say why"
        );
    }
}

#[test]
fn an_unimplemented_server_request_leaves_the_session_able_to_run_a_turn() {
    let mut adapter = adapter();
    ready(&mut adapter);
    let frame = json!({"id": 4242, "method": "attestation/generate", "params": {}});
    ingest(&mut adapter, &frame);
    running_turn(&mut adapter);
    let completed = json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}
    }});
    let IngressDisposition::Events(events) = ingest(&mut adapter, &completed) else {
        panic!("the session must still complete a turn");
    };
    assert!(matches!(events[0], IncomingEvent::Turn { .. }));
}

#[test]
fn a_known_approval_on_an_unknown_turn_still_fails_hard_instead_of_replying_not_found() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let frame = json!({"id": 51, "method": "item/fileChange/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-absent", "itemId": "item-1"
    }});
    assert!(
        adapter
            .ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper)
            .is_err(),
        "a known approval on a stale turn must not be laundered into a polite error reply"
    );
}

#[test]
fn malformed_thread_goal_updated_is_ignored_without_failing_the_managed_session() {
    let mut adapter = adapter();
    ready(&mut adapter);
    let frame = json!({"method":"thread/goal/updated","params":{
        "threadId":"thread-1","goal":{"text":"ship the release"}
    }});
    let (disposition, captured) =
        capture_diagnostics(|| adapter.ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper));
    assert!(
        matches!(disposition, Ok(IngressDisposition::IgnoredLate)),
        "thread/goal/updated must not kill the session: {disposition:?}"
    );
    assert_eq!(captured.matches(UNPROJECTED_DIAGNOSTIC).count(), 0);
}

#[test]
fn unprojected_notifications_are_recorded_and_ignored_without_transcript_items() {
    let mut adapter = adapter();
    ready(&mut adapter);
    for method in UNPROJECTED_NOTIFICATIONS {
        let frame = json!({"method": method, "params": {"threadId": "thread-1"}});
        let (disposition, captured) =
            capture_diagnostics(|| adapter.ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper));
        assert!(
            matches!(disposition, Ok(IngressDisposition::IgnoredLate)),
            "{method} must be ignored rather than projected: {disposition:?}"
        );
        assert_eq!(
            captured.matches(UNPROJECTED_DIAGNOSTIC).count(),
            1,
            "{method} must be recorded exactly once"
        );
    }
}

#[test]
fn server_request_resolved_cancels_the_pending_permission_row() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let approval = json!({"id": 61, "method": "item/fileChange/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "item-1"
    }});
    let IngressDisposition::Events(events) = ingest(&mut adapter, &approval) else {
        panic!("the approval must register a permission row");
    };
    assert!(matches!(events[0], IncomingEvent::Permission { .. }));

    let resolved = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-1","requestId":61
    }});
    let IngressDisposition::Events(events) = ingest(&mut adapter, &resolved) else {
        panic!("a harness-side resolution must terminalize the row");
    };
    let [IncomingEvent::PermissionResolved { state, .. }] = events.as_slice() else {
        panic!("expected exactly one permission resolution, got {events:?}");
    };
    assert_eq!(
        *state,
        ServerRequestState::Cancelled,
        "the wire carries no decision, so only Cancelled is truthful"
    );
}

#[test]
fn a_repeated_server_request_resolved_is_ignored_rather_than_conflicting() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let approval = json!({"id": 62, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": "thread-1", "turnId": "turn-1", "itemId": "item-2"
    }});
    ingest(&mut adapter, &approval);
    let resolved = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-1","requestId":62
    }});
    ingest(&mut adapter, &resolved);
    assert!(matches!(
        ingest(&mut adapter, &resolved),
        IngressDisposition::IgnoredLate
    ));
}

#[test]
fn server_request_resolved_for_an_unknown_request_is_ignored_rather_than_fatal() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let resolved = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-1","requestId":"never-registered"
    }});
    assert!(matches!(
        ingest(&mut adapter, &resolved),
        IngressDisposition::IgnoredLate
    ));
}

#[test]
fn reasoning_summary_deltas_coalesce_into_one_thought_and_complete() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);

    let started = json!({"method":"item/started","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{"type":"reasoning","id":"reason-1"}
    }});
    assert!(
        matches!(ingest(&mut adapter, &started), IngressDisposition::Events(events) if events.is_empty()),
        "an empty reasoning item must not emit a placeholder thought"
    );

    for delta in ["Checking the ", "adapter contract"] {
        let frame = json!({"method":"item/reasoning/summaryTextDelta","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":"reason-1",
            "summaryIndex":0,"delta":delta
        }});
        let IngressDisposition::Events(events) = ingest(&mut adapter, &frame) else {
            panic!("a summary delta must stream");
        };
        let [
            IncomingEvent::Item {
                payload: NormalizedPayload::ThoughtSummary { summary },
                lifecycle: ItemLifecycle::Streaming,
                update_mode,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("a summary delta must append a thought, got {events:?}");
        };
        assert_eq!(summary.as_str(), delta);
        assert_eq!(*update_mode, ItemUpdateMode::Append);
    }

    let completed = json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{"type":"reasoning","id":"reason-1",
                "summary":["Checking the adapter contract"]}
    }});
    let IngressDisposition::Events(events) = ingest(&mut adapter, &completed) else {
        panic!("the completed reasoning item must project its real text");
    };
    let [
        IncomingEvent::Item {
            payload: NormalizedPayload::ThoughtSummary { summary },
            lifecycle: ItemLifecycle::Completed,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected a completed thought, got {events:?}");
    };
    assert_eq!(
        summary.as_str(),
        "Checking the adapter contract",
        "the completed item must carry the real reasoning text, never a placeholder"
    );
}

#[test]
fn raw_reasoning_content_deltas_are_accepted_but_never_projected() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let frame = json!({"method":"item/reasoning/textDelta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"reason-2",
        "contentIndex":0,"delta":"weighing the options"
    }});
    assert!(
        matches!(
            ingest(&mut adapter, &frame),
            IngressDisposition::DroppedRawReasoning
        ),
        "Codex shows the reasoning summary only; the drop is deliberate, not late"
    );
}

#[test]
fn a_new_reasoning_summary_part_separates_coalesced_thoughts() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let first = json!({"method":"item/reasoning/summaryPartAdded","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"reason-3","summaryIndex":0
    }});
    assert!(
        matches!(
            ingest(&mut adapter, &first),
            IngressDisposition::IgnoredLate
        ),
        "the first summary part needs no separator"
    );
    let second = json!({"method":"item/reasoning/summaryPartAdded","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"reason-3","summaryIndex":1
    }});
    let IngressDisposition::Events(events) = ingest(&mut adapter, &second) else {
        panic!("a later summary part must separate itself from the previous one");
    };
    let [
        IncomingEvent::Item {
            payload: NormalizedPayload::ThoughtSummary { summary },
            update_mode,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected a separator append, got {events:?}");
    };
    assert_eq!(summary.as_str(), "\n\n");
    assert_eq!(*update_mode, ItemUpdateMode::Append);
}

#[test]
fn an_unknown_dynamic_tool_call_is_refused_without_tearing_the_runtime_down() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);
    let request = json!({"id":"unknown-tool-1","method":"item/tool/call","params":{
        "threadId":"thread-1","turnId":"turn-1","callId":"call-1",
        "tool":"mystery_tool","arguments":{"url":"http://127.0.0.1:43124/proof"}
    }});
    let (disposition, diagnostics) =
        capture_diagnostics(|| adapter.ingest(&serde_json::to_vec(&request).unwrap(), &Mapper));
    let IngressDisposition::Events(events) = disposition
        .unwrap_or_else(|error| panic!("an unknown tool must not tear the runtime down: {error}"))
    else {
        panic!("an unknown tool call must answer the caller");
    };
    let [IncomingEvent::HostToolReply { bytes }] = events.as_slice() else {
        panic!("expected exactly one wire reply, got {events:?}");
    };
    let reply: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(reply["id"], json!("unknown-tool-1"));
    assert_eq!(reply["result"]["success"], json!(false));
    assert_eq!(reply.get("error"), None);
    assert!(
        diagnostics.contains(UNPROJECTED_DIAGNOSTIC),
        "the refusal must be recorded, got {diagnostics}"
    );

    let running = json!({"method":"item/agentMessage/textDelta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"message-1","delta":"still alive"
    }});
    adapter
        .ingest(&serde_json::to_vec(&running).unwrap(), &Mapper)
        .expect("the turn must survive an unknown tool call");
}

#[test]
fn dense_child_and_parent_mcp_notifications_preserve_live_turns_and_fail_closed_on_requests() {
    let mut adapter = adapter();
    ready(&mut adapter);
    running_turn(&mut adapter);

    // Spawn and bind a subagent thread, just like Codex does during multi-agent runs.
    let spawn = json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{
            "type":"subAgentActivity","id":"sub-1","agentThreadId":"child-thread-1",
            "agentPath":"/root/worker_1","kind":"started"
        }
    }});
    ingest(&mut adapter, &spawn);

    // Reproduces the live production shape: child thread completes an MCP git tree tool call
    // whose structuredContent tree exceeds both 512 array entries and 16,384 JSON nodes.
    let tree_entries: Vec<Value> = (0..2_500)
        .map(|i| json!({"path": format!("src/mod_{i}.rs"), "mode": "100644", "type": "blob", "sha": format!("abc{i:06}"), "size": i, "url": format!("https://example.test/blob/{i}")}))
        .collect();
    let child_mcp = json!({"method":"item/completed","params":{
        "threadId":"child-thread-1","turnId":"child-turn-1","completedAtMs":1795300010,
        "item":{
            "type":"mcpToolCall","id":"child-mcp-1","server":"mcp_apps","tool":"git.fetch_tree",
            "status":"completed",
            "arguments":{"url":"https://example.test/trees/main?recursive=1"},
            "result":{"content":[{"type":"text","text":"truncated preview"}],"structuredContent":{"tree":tree_entries}}
        }
    }});
    let child_disp = adapter
        .ingest(&serde_json::to_vec(&child_mcp).unwrap(), &Mapper)
        .expect("dense child mcpToolCall must not fail parent session");
    assert!(matches!(child_disp, IngressDisposition::IgnoredLate));

    // Bound child non-item progress notification after subAgentActivity completion also stays safe.
    let child_completed_activity = json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{
            "type":"subAgentActivity","id":"sub-2","agentThreadId":"child-thread-2",
            "agentPath":"/root/worker_2","kind":"completed"
        }
    }});
    ingest(&mut adapter, &child_completed_activity);
    let child_progress = json!({"method":"item/mcpToolCall/progress","params":{
        "threadId":"child-thread-2","turnId":"child-turn-2","itemId":"mcp-2","message":"working"
    }});
    assert!(matches!(
        ingest(&mut adapter, &child_progress),
        IngressDisposition::IgnoredLate
    ));

    // Oversized child userMessage (>16 KiB) clips cleanly instead of tearing down parent turn.
    let child_prompt = "a".repeat(20_000);
    let child_user_msg = json!({"method":"item/completed","params":{
        "threadId":"child-thread-1","turnId":"child-turn-1","item":{
            "type":"userMessage","id":"child-user-1",
            "content":[{"type":"text","text": child_prompt}]
        }
    }});
    let child_user_disp = adapter
        .ingest(&serde_json::to_vec(&child_user_msg).unwrap(), &Mapper)
        .expect("oversized child userMessage clips safely");
    assert!(matches!(child_user_disp, IngressDisposition::Events(ref ev) if !ev.is_empty()));

    // Parent mcpToolCall with >512 entries & >256 object members projects bounded summary + notice.
    let wide_obj: serde_json::Map<String, Value> =
        (0..300).map(|k| (format!("key_{k}"), json!(k))).collect();
    let parent_mcp = json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{
            "type":"mcpToolCall","id":"parent-mcp-1","server":"mcp_apps","tool":"git.fetch_tree",
            "status":"completed",
            "arguments": wide_obj,
            "result":{"content":[],"structuredContent":{"tree":tree_entries}}
        }
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&parent_mcp).unwrap(), &Mapper)
        .expect("dense parent mcpToolCall must project bounded output")
    else {
        panic!("expected projected parent MCP item");
    };
    let Some(IncomingEvent::Item {
        payload: NormalizedPayload::ToolCall { output_summary, .. },
        ..
    }) = events.first()
    else {
        panic!("expected ToolCall item, got {events:?}");
    };
    let text = output_summary.as_ref().expect("bounded summary").as_str();
    assert!(text.contains("[truncated oversized payload]"), "{text}");

    // Dense rawResponseItem / codex/event / turn/completed with turn.items all stay non-fatal.
    let raw_item = json!({"method":"rawResponseItem/completed","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{"type":"function_call_output","output":vec!["x"; 600]}
    }});
    assert!(matches!(
        ingest(&mut adapter, &raw_item),
        IngressDisposition::IgnoredLate
    ));

    let turn_done = json!({"method":"turn/completed","params":{
        "threadId":"thread-1",
        "turn":{"id":"turn-1","status":"completed","items":vec![json!({"id":"x"}); 600]}
    }});
    let IngressDisposition::Events(done_events) = ingest(&mut adapter, &turn_done) else {
        panic!("turn/completed must survive dense turn.items");
    };
    assert!(matches!(done_events[0], IncomingEvent::Turn { .. }));

    // A server request carrying dense payload MUST STILL fail closed!
    let mut adapter_req = self::adapter();
    ready(&mut adapter_req);
    running_turn(&mut adapter_req);
    let dense_req = json!({"id": 777, "method": "item/commandExecution/requestApproval", "params": {
        "threadId":"thread-1","turnId":"turn-1","itemId":"cmd-1","extra":vec![1; 600]
    }});
    assert!(
        adapter_req
            .ingest(&serde_json::to_vec(&dense_req).unwrap(), &Mapper)
            .is_err(),
        "dense server request must still fail closed"
    );
}
