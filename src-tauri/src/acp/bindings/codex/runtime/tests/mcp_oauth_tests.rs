use super::*;
use crate::acp::{
    bindings::runtime::NativeRuntime,
    mcp::{McpChangedV1, McpChannel},
};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageChatId},
    scheduler::RuntimeOwner,
    session_control::SessionControl,
};
use std::sync::{Arc, Mutex};

fn test_owner() -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse("project-oauth").unwrap(),
        chat_id: SageChatId::parse("chat-oauth").unwrap(),
        session_id: SageAgentSessionId::parse("session-oauth").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

fn attach_live_codex(
    codex: CodexRuntime,
) -> (
    NativeRuntime,
    Arc<McpChannel>,
    Arc<Mutex<Vec<McpChangedV1>>>,
) {
    let channel = Arc::new(McpChannel::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink_seen = Arc::clone(&seen);
    channel.set_sink(Arc::new(move |notice| {
        sink_seen.lock().unwrap().push(notice);
    }));
    let mut runtime = NativeRuntime::new(codex);
    runtime.attach_mcp(test_owner(), Arc::clone(&channel));
    (runtime, channel, seen)
}

#[test]
fn oauth_login_completed_triggers_relist_and_publishes_channel_notice_without_blocking_user_rpc() {
    let mut codex = fixture_runtime();
    ready(&mut codex);
    let (mut runtime, _channel, seen) = attach_live_codex(codex);

    let batch = runtime
        .ingest(
            &frame(json!({
                "method": "mcpServer/oauthLogin/completed",
                "params": {
                    "name": "github",
                    "success": true,
                    "error": null,
                    "loginId": "login-1",
                    "threadId": "thread-1"
                }
            })),
            &Mapper,
        )
        .expect("oauth completed notification");
    assert!(matches!(batch.events(), [AdapterEvent::Absorbed]));
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().idle_writable());
    let refresh_id = request_id(&batch.egress()[0]);
    let sent_refresh: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(sent_refresh["method"], "mcpServerStatus/list");
    assert_eq!(sent_refresh["params"]["threadId"], "thread-1");
    runtime
        .resolve_egress(batch.egress()[0].token().clone(), EgressResolution::Written)
        .unwrap();

    // Concurrent user `/mcp` list still runs independently with its own request id.
    let user_egress = runtime
        .session_control(&SessionControl::ReadMcpServers)
        .expect("user read stays independent");
    let user_id = request_id(&user_egress);
    assert_ne!(user_id, refresh_id);
    runtime
        .resolve_egress(user_egress.into_token(), EgressResolution::Written)
        .unwrap();

    let refresh_reply = runtime
        .ingest(
            &frame(json!({
                "id": refresh_id,
                "result": { "data": [], "nextCursor": null }
            })),
            &Mapper,
        )
        .expect("refresh answer");
    assert!(matches!(refresh_reply.events(), [AdapterEvent::Absorbed]));
    assert_eq!(runtime.take_native_rpc_reply(), None);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap()[0].revision, 1);
    assert_eq!(seen.lock().unwrap()[0].sage_chat_id.as_str(), "chat-oauth");

    runtime
        .ingest(
            &frame(json!({
                "id": user_id,
                "result": { "data": [], "nextCursor": null }
            })),
            &Mapper,
        )
        .expect("user read answer");
    assert!(matches!(
        runtime.take_native_rpc_reply(),
        Some(crate::acp::goal::NativeRpcReply::McpServers(_))
    ));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn oauth_login_completed_before_bind_queues_until_ready_and_error_reply_skips_notice() {
    let mut codex = fixture_runtime();
    initialize(&mut codex);
    let (mut runtime, _channel, seen) = attach_live_codex(codex);

    let pre_bind = runtime
        .ingest(
            &frame(json!({
                "method": "mcpServer/oauthLogin/completed",
                "params": {
                    "name": "notion",
                    "success": true,
                    "threadId": null
                }
            })),
            &Mapper,
        )
        .expect("pre-bind oauth completed queues");
    assert!(matches!(pre_bind.events(), [AdapterEvent::Absorbed]));
    assert!(pre_bind.egress().is_empty());

    let new_session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: None,
        })
        .expect("new session");
    let start_id = request_id(&new_session);
    runtime
        .resolve_egress(new_session.into_token(), EgressResolution::Queued)
        .unwrap();
    let bound = runtime
        .ingest(
            &frame(json!({
                "id": start_id,
                "result": { "thread": { "id": "thread-1" } }
            })),
            &Mapper,
        )
        .expect("session bound flushes queued refresh");
    assert_eq!(bound.egress().len(), 1);
    let refresh_id = request_id(&bound.egress()[0]);
    let refresh_frame: Value = serde_json::from_slice(bound.egress()[0].frame().payload()).unwrap();
    assert_eq!(refresh_frame["method"], "mcpServerStatus/list");
    runtime
        .resolve_egress(bound.egress()[0].token().clone(), EgressResolution::Written)
        .unwrap();

    // A refresh error does not publish a UI notice or clobber user replies.
    runtime
        .ingest(
            &frame(json!({
                "id": refresh_id,
                "error": { "code": -32603, "message": "transient" }
            })),
            &Mapper,
        )
        .expect("error reply absorbed");
    assert_eq!(runtime.take_native_rpc_reply(), None);
    assert!(seen.lock().unwrap().is_empty());

    // Foreign-thread notifications after bind fail closed like all notices.
    let foreign = runtime.ingest(
        &frame(json!({
            "method": "mcpServer/oauthLogin/completed",
            "params": {
                "name": "notion",
                "success": true,
                "threadId": "foreign-thread"
            }
        })),
        &Mapper,
    );
    assert!(matches!(foreign, Err(AdapterRuntimeError::Operation)));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn bulky_or_oversized_oauth_refresh_reply_handles_channel_and_recovery_cleanly() {
    let mut codex = fixture_runtime();
    ready(&mut codex);
    let (mut runtime, _channel, seen) = attach_live_codex(codex);

    let batch = runtime
        .ingest(
            &frame(json!({
                "method": "mcpServer/oauthLogin/completed",
                "params": { "name": "huge", "success": true }
            })),
            &Mapper,
        )
        .expect("oauth completed");
    let refresh_id = request_id(&batch.egress()[0]);
    runtime
        .resolve_egress(batch.egress()[0].token().clone(), EgressResolution::Written)
        .unwrap();

    let mut tools = serde_json::Map::new();
    for index in 0..300 {
        tools.insert(
            format!("tool_{index}"),
            json!({ "name": format!("tool_{index}") }),
        );
    }
    let bulky = frame(json!({
        "id": refresh_id,
        "result": {
            "data": [{
                "name": "huge",
                "authStatus": "oAuth",
                "tools": tools,
                "resources": [],
                "resourceTemplates": []
            }],
            "nextCursor": null
        }
    }));
    runtime
        .discard_invalid_response(&bulky)
        .expect("bulky refresh accepted");
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap()[0].revision, 1);

    let batch_two = runtime
        .ingest(
            &frame(json!({
                "method": "mcpServer/oauthLogin/completed",
                "params": { "name": "huge", "success": true }
            })),
            &Mapper,
        )
        .expect("second oauth completed");
    let oversize_id = request_id(&batch_two.egress()[0]);
    runtime
        .resolve_egress(
            batch_two.egress()[0].token().clone(),
            EgressResolution::Written,
        )
        .unwrap();
    runtime
        .accept_oversized_response(oversize_id)
        .expect("oversized refresh does not fail session");
    assert_eq!(runtime.take_native_rpc_reply(), None);
    assert_eq!(seen.lock().unwrap().len(), 1);
}
