use std::sync::{Arc, Mutex};

use sage_acp_service::{
    AgentsMcpServer, AgentsOrchestrationPort, ArtifactsMcpServer, DelegationPortError,
    HarnessListing, MessageArgs, SpawnArgs, StoreArtifactsPort, WaitArgs,
};
use sage_browser::{BrowserMcpServer, BrowserScope, FakeBrowserCapability};
use sage_db::artifacts::ArtifactStore;
use sage_workbench_store::{DelegatedSubthreadRead, DelegatedSubthreadSummary};
use serde_json::{Value, json};

struct StubAgentsPort;

fn stub_summary(id: &str, title: &str, status: &str) -> DelegatedSubthreadSummary {
    DelegatedSubthreadSummary {
        child_chat_id: id.into(),
        project_id: "proj-1".into(),
        parent_chat_id: "chat-1".into(),
        root_chat_id: "chat-1".into(),
        title: title.into(),
        role: "worker".into(),
        depth: 1,
        binding_id: Some("antigravity".into()),
        model_id: Some("gemini-4-neon".into()),
        access_mode: "readOnly".into(),
        workspace_mode: "readOnly".into(),
        status: status.into(),
        turn_count: 1,
        changed_files_count: 0,
        needs_approval: false,
        needs_input: false,
        created_at: 100,
        updated_at: 200,
    }
}

impl AgentsOrchestrationPort for StubAgentsPort {
    fn list_harnesses(&self) -> Result<Vec<HarnessListing>, DelegationPortError> {
        Ok(vec![HarnessListing {
            binding_id: "antigravity".into(),
            name: "Antigravity".into(),
            default_model_id: Some("gemini-4-neon".into()),
            models: vec!["gemini-4-neon".into()],
        }])
    }

    fn spawn_subthread(
        &self,
        args: SpawnArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        Ok(stub_summary("sub-1", &args.title, "running"))
    }

    fn message_subthread(
        &self,
        args: MessageArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        Ok(stub_summary(&args.subthread_id, "Follow-up", "running"))
    }

    fn list_subthreads(&self) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError> {
        Ok(vec![stub_summary("sub-1", "Audit", "completed")])
    }

    fn read_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadRead, DelegationPortError> {
        Ok(DelegatedSubthreadRead {
            summary: stub_summary(subthread_id, "Audit", "completed"),
            latest_assistant_text: Some("All clear.".into()),
            changed_files: vec![],
            artifacts: vec![],
        })
    }

    fn wait_subthread(
        &self,
        _args: WaitArgs,
    ) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError> {
        Ok(vec![stub_summary("sub-1", "Audit", "completed")])
    }

    fn cancel_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        Ok(stub_summary(subthread_id, "Audit", "cancelled"))
    }
}

fn rpc_artifacts(server: &ArtifactsMcpServer<StoreArtifactsPort>, req: &Value) -> Option<Value> {
    server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .map(|raw| serde_json::from_slice(&raw).unwrap())
}

fn rpc_agents(server: &AgentsMcpServer<StubAgentsPort>, req: &Value) -> Option<Value> {
    server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .map(|raw| serde_json::from_slice(&raw).unwrap())
}

fn rpc_browser(server: &mut BrowserMcpServer<FakeBrowserCapability>, req: &Value) -> Option<Value> {
    let raw = server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .expect("browser handle ok");
    (!raw.is_empty()).then(|| serde_json::from_slice(&raw).unwrap())
}

fn assert_standard_lifecycle(mut send: impl FnMut(&Value) -> Option<Value>) {
    // Supported protocol version is echoed; unknown envelope extension field is tolerated.
    let init = send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "agy" } },
        "_meta": { "traceId": "t-1" }
    }))
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");

    // Unsupported version falls back cleanly to 2025-06-18.
    let fallback = send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "initialize",
        "params": { "protocolVersion": "2099-01-01" }
    }))
    .unwrap();
    assert_eq!(fallback["result"]["protocolVersion"], "2025-06-18");

    // notifications/initialized yields no response.
    assert!(
        send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none(),
        "notification must not emit a response"
    );

    // ping, resources/list, and prompts/list respond cleanly without -32601.
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" })).unwrap()["result"],
        json!({})
    );
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" })).unwrap()["result"],
        json!({ "resources": [] })
    );
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 5, "method": "prompts/list" })).unwrap()["result"],
        json!({ "prompts": [] })
    );
}

#[test]
fn all_three_mcp_servers_support_standard_lifecycle_meta_and_null_arguments() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let artifacts = ArtifactsMcpServer::new(Arc::new(StoreArtifactsPort::new(
        store,
        "proj-1",
        "chat-1",
        Arc::new(Mutex::new(None)),
    )));
    assert_standard_lifecycle(|req| rpc_artifacts(&artifacts, req));

    let agents = AgentsMcpServer::new(Arc::new(StubAgentsPort));
    assert_standard_lifecycle(|req| rpc_agents(&agents, req));

    let scope = BrowserScope {
        session_id: "sess-1".into(),
        tab_id: 1,
    };
    let mut fake = FakeBrowserCapability::default();
    fake.open_tab(scope.clone());
    let (mut browser, token) = BrowserMcpServer::issue(fake, scope, 1000);
    browser.connect(&token, "sess-1", 1000).unwrap();
    assert_standard_lifecycle(|req| rpc_browser(&mut browser, req));

    // Verify _meta + future extension field + omitted/null arguments succeed on all 3 servers.
    for variant in [
        json!({ "name": "sage_list_artifacts", "_meta": { "progressToken": "tok-1" }, "task": { "ttl": 30 } }),
        json!({ "name": "sage_list_artifacts", "arguments": null, "_meta": { "progressToken": 7 } }),
    ] {
        let resp = rpc_artifacts(
            &artifacts,
            &json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": variant }),
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        assert!(resp["result"]["structuredContent"].is_object());
    }

    for variant in [
        json!({ "name": "sage_list_harnesses", "_meta": { "progressToken": "tok-2" }, "task": { "ttl": 30 } }),
        json!({ "name": "sage_list_subthreads", "arguments": null, "_meta": { "progressToken": 8 } }),
    ] {
        let resp = rpc_agents(
            &agents,
            &json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": variant }),
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        assert!(
            resp["result"]["structuredContent"].is_object(),
            "structuredContent must be an object: {resp}"
        );
    }

    for variant in [
        json!({ "name": "listSurfaces", "_meta": { "progressToken": "tok-3" }, "task": { "ttl": 30 } }),
        json!({ "name": "listSurfaces", "arguments": null, "_meta": { "progressToken": 9 } }),
        json!({ "name": "listSurfaces", "arguments": { "includeChatTabs": null }, "_meta": { "progressToken": 10 } }),
        json!({ "name": "snapshotPage", "arguments": { "scope": null }, "_meta": { "progressToken": 11 } }),
    ] {
        let resp = rpc_browser(
            &mut browser,
            &json!({ "jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": variant }),
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        assert!(resp["result"]["structuredContent"].is_object(), "{resp}");
    }
}

#[test]
fn all_mcp_tools_roundtrip_and_preserve_argument_error_details() {
    // 1. sage-artifacts: all 5 tools + bad argument detail.
    let store = ArtifactStore::open_in_memory().unwrap();
    let artifacts = ArtifactsMcpServer::new(Arc::new(StoreArtifactsPort::new(
        store,
        "proj-1",
        "chat-1",
        Arc::new(Mutex::new(None)),
    )));
    let call_art = |name: &str, args: Value| {
        rpc_artifacts(
            &artifacts,
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args, "_meta": { "progressToken": "p1" } }
            }),
        )
        .unwrap()
    };
    let created = call_art(
        "sage_create_artifact",
        json!({ "artifact_id": "plan-1", "title": "Plan", "kind": "markdown", "content": "Step A" }),
    );
    assert_eq!(created["result"]["isError"], false);
    let patched = call_art(
        "sage_patch_artifact",
        json!({ "artifact_id": "plan-1", "find": "Step A", "replace": "Step A1", "append": "Step B" }),
    );
    assert_eq!(patched["result"]["isError"], false);
    assert_eq!(patched["result"]["structuredContent"]["version"], 2);
    let updated = call_art(
        "sage_update_artifact",
        json!({ "artifact_id": "plan-1", "content": "Final v3" }),
    );
    assert_eq!(updated["result"]["structuredContent"]["version"], 3);
    let read = call_art(
        "sage_read_artifact",
        json!({ "artifact_id": "plan-1", "version": 2 }),
    );
    assert!(
        read["result"]["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("Step A1")
    );
    let bad_art = call_art("sage_list_artifacts", json!({ "bogus": 1 }));
    assert_eq!(bad_art["result"]["isError"], true);
    assert!(
        bad_art["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("bogus")
    );

    // 2. sage-agents: all 7 tools return object structuredContent + bad arg detail.
    let agents = AgentsMcpServer::new(Arc::new(StubAgentsPort));
    let call_ag = |name: &str, args: Value| {
        rpc_agents(
            &agents,
            &json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": name, "arguments": args, "_meta": { "progressToken": "p2" } }
            }),
        )
        .unwrap()
    };
    for (tool, args, expected_key) in [
        ("sage_list_harnesses", json!({}), "harnesses"),
        (
            "sage_spawn_subthread",
            json!({ "title": "Audit", "prompt": "Check MCP" }),
            "childChatId",
        ),
        (
            "sage_message_subthread",
            json!({ "subthreadId": "sub-1", "prompt": "More" }),
            "childChatId",
        ),
        ("sage_list_subthreads", json!({}), "subthreads"),
        (
            "sage_read_subthread",
            json!({ "subthreadId": "sub-1" }),
            "latestAssistantText",
        ),
        (
            "sage_wait_subthread",
            json!({ "timeoutSecs": 5 }),
            "subthreads",
        ),
        (
            "sage_cancel_subthread",
            json!({ "subthreadId": "sub-1" }),
            "status",
        ),
    ] {
        let resp = call_ag(tool, args);
        assert_eq!(resp["result"]["isError"], false, "{tool}: {resp}");
        assert!(
            resp["result"]["structuredContent"]
                .get(expected_key)
                .is_some(),
            "{tool} missing {expected_key}: {resp}"
        );
    }
    let bad_ag = call_ag("sage_read_subthread", json!({ "bogus": 1 }));
    assert_eq!(bad_ag["result"]["isError"], true);
    assert!(
        bad_ag["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("bogus")
    );

    // 3. sage-browser: tool round-trip + bad argument detail preserved in -32602.
    let scope = BrowserScope {
        session_id: "sess-1".into(),
        tab_id: 1,
    };
    let mut fake = FakeBrowserCapability::default();
    fake.open_tab(scope.clone());
    let (mut browser, token) = BrowserMcpServer::issue(fake, scope, 1000);
    browser.connect(&token, "sess-1", 1000).unwrap();
    let bad_browser = rpc_browser(
        &mut browser,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "listSurfaces", "arguments": { "bogus": true }, "_meta": { "progressToken": "p3" } }
        }),
    )
    .unwrap();
    assert_eq!(bad_browser["error"]["code"], -32602);
    assert!(
        bad_browser["error"]["message"]
            .as_str()
            .unwrap()
            .contains("bogus"),
        "{bad_browser}"
    );
}
