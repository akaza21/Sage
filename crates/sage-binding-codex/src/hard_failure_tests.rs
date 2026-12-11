use sage_test_support::test_diagnostics::capture_diagnostics;

use crate::test_identity::{MANAGED_CODEX_HOME, user_agent};
use serde_json::{Value, json};

use sage_acp_core::NoResources as Mapper;
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::NormalizedPayload,
    lifecycle::ServerRequestState,
};

use super::incoming::UNPROJECTED_DIAGNOSTIC;
use super::state::CodexAdapter;
use super::{IncomingEvent, IngressDisposition};

const UNIMPLEMENTED_SERVER_REQUESTS: [&str; 4] = [
    "account/chatgptAuthTokens/refresh",
    "attestation/generate",
    "applyPatchApproval",
    "execCommandApproval",
];

pub(super) fn adapter() -> CodexAdapter {
    CodexAdapter::for_test(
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

    let spawn = json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{
            "type":"subAgentActivity","id":"sub-1","agentThreadId":"child-thread-1",
            "agentPath":"/root/worker_1","kind":"started"
        }
    }});
    ingest(&mut adapter, &spawn);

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
    assert!(matches!(
        child_disp,
        IngressDisposition::Events(ref events)
            if matches!(events.as_slice(), [IncomingEvent::ChildLiveItem { .. }])
    ));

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

    let mut adapter_req = self::adapter();
    ready(&mut adapter_req);
    running_turn(&mut adapter_req);
    let dense_req = json!({"id": 777, "method": "item/commandExecution/requestApproval", "params": {
        "threadId":"thread-1","turnId":"turn-1","itemId":"cmd-1","extra":vec![1; 600]
    }});
    assert!(
        matches!(
            adapter_req
                .ingest(&serde_json::to_vec(&dense_req).unwrap(), &Mapper)
                .expect("dense approval request compacts and projects cleanly"),
            IngressDisposition::Events(_)
        ),
        "dense approval request should project cleanly"
    );
}
