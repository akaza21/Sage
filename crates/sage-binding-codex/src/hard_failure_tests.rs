use sage_test_support::test_diagnostics::capture_diagnostics;
use serde_json::{Value, json};

use sage_acp_protocol::intent::NormalizedPayload;

use super::incoming::UNPROJECTED_DIAGNOSTIC;
use super::tests::{
    adapter, answered_at_once, asked, events, ingest, live, ready, server_request, turn_completed,
    turn_frame, withdrawn_by_codex,
};
use super::{IncomingEvent, IngressDisposition};

#[test]
fn unimplemented_server_requests_are_answered_rather_than_tearing_the_runtime_down() {
    let mut adapter = adapter();
    ready(&mut adapter);
    for method in [
        "account/chatgptAuthTokens/refresh",
        "attestation/generate",
        "applyPatchApproval",
        "execCommandApproval",
        "currentTime/read",
    ] {
        let reply = answered_at_once(
            &mut adapter,
            &json!({"id":method,"method":method,"params":{}}),
        );
        assert_eq!(reply["id"], method);
        assert_eq!(reply["error"]["code"], -32601, "{method}");
        assert!(reply.get("result").is_none(), "{method} did not succeed");
    }
}

#[test]
fn an_approval_codex_resolves_itself_leaves_no_card() {
    let mut adapter = live();
    let approval = server_request(
        json!(61),
        "item/fileChange/requestApproval",
        json!({"itemId":"item-1"}),
    );
    asked(&mut adapter, &approval);
    withdrawn_by_codex(&mut adapter, json!(61));
}

#[test]
fn raw_reasoning_content_deltas_are_accepted_but_never_projected() {
    let delta = json!({"itemId":"reason-2","contentIndex":0,"delta":"weighing the options"});
    assert_eq!(
        ingest(&mut live(), &turn_frame("item/reasoning/textDelta", delta)),
        IngressDisposition::DroppedRawReasoning
    );
}

#[test]
fn an_unknown_dynamic_tool_call_is_refused_without_tearing_the_runtime_down() {
    let mut adapter = live();
    let request = server_request(
        json!("unknown-tool-1"),
        "item/tool/call",
        json!({"callId":"call-1","tool":"mystery_tool","arguments":{}}),
    );
    let (reply, diagnostics) = capture_diagnostics(|| answered_at_once(&mut adapter, &request));
    assert_eq!(reply["id"], "unknown-tool-1");
    assert_eq!(reply["result"]["success"], false);
    assert!(diagnostics.contains(UNPROJECTED_DIAGNOSTIC));
    events(&mut adapter, &turn_completed("turn-1", "completed"));
}

fn mcp_call(id: &str, arguments: Value) -> Value {
    json!({"item":{
        "type":"mcpToolCall","id":id,"server":"mcp_apps","tool":"git.fetch_tree",
        "status":"completed","arguments":arguments,
        "result":{"content":[],"structuredContent":{"tree":vec![json!({"path":"a.rs"}); 2_500]}}
    }})
}

#[test]
fn dense_frames_of_a_turn_and_its_helpers_keep_the_turn_alive() {
    let mut adapter = live();
    let helper = |id: &str, thread: &str, kind: &str| {
        turn_frame(
            "item/completed",
            json!({"item":{"type":"subAgentActivity","id":id,"agentThreadId":thread,
                "agentPath":"/root/worker","kind":kind}}),
        )
    };
    let from = |thread: &str, method: &str, extra: Value| {
        let mut frame = turn_frame(method, extra);
        frame["params"]["threadId"] = json!(thread);
        frame["params"]["turnId"] = json!("child-turn");
        frame
    };
    ingest(&mut adapter, &helper("sub-1", "child-1", "started"));
    let child_call = from(
        "child-1",
        "item/completed",
        mcp_call("child-mcp", json!({})),
    );
    assert!(matches!(
        events(&mut adapter, &child_call)[..],
        [IncomingEvent::ChildLiveItem { .. }]
    ));
    let long_message = json!({"item":{"type":"userMessage","id":"child-user",
        "content":[{"type":"text","text":"a".repeat(20_000)}]}});
    let long_message = from("child-1", "item/completed", long_message);
    assert!(!events(&mut adapter, &long_message).is_empty());
    ingest(&mut adapter, &helper("sub-2", "child-2", "completed"));
    let progress = json!({"itemId":"mcp-2","message":"working"});
    assert_eq!(
        ingest(
            &mut adapter,
            &from("child-2", "item/mcpToolCall/progress", progress)
        ),
        IngressDisposition::IgnoredLate
    );

    let wide: serde_json::Map<String, Value> =
        (0..300).map(|k| (format!("key_{k}"), json!(k))).collect();
    let parent_call = turn_frame("item/completed", mcp_call("parent-mcp", json!(wide)));
    let projected = events(&mut adapter, &parent_call);
    let Some(IncomingEvent::Item {
        payload:
            NormalizedPayload::ToolCall {
                output_summary: Some(output),
                ..
            },
        ..
    }) = projected.first()
    else {
        panic!("expected a tool row, got {projected:?}");
    };
    assert!(output.as_str().contains("[truncated oversized payload]"));

    let raw_item = json!({"item":{"type":"function_call_output","output":vec!["x"; 600]}});
    assert_eq!(
        ingest(
            &mut adapter,
            &turn_frame("rawResponseItem/completed", raw_item)
        ),
        IngressDisposition::IgnoredLate
    );
    let approval = server_request(
        json!(777),
        "item/commandExecution/requestApproval",
        json!({"itemId":"cmd-1","extra":vec![1; 600]}),
    );
    asked(&mut adapter, &approval);
    let mut done = turn_completed("turn-1", "completed");
    done["params"]["turn"]["items"] = json!(vec![json!({"id":"x"}); 600]);
    assert!(matches!(
        events(&mut adapter, &done).last(),
        Some(IncomingEvent::Turn { .. })
    ));
}
