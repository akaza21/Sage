use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_acp_core::Prompt;
use sage_acp_protocol::contract::{
    ClientIntentId, EntityRevision, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId,
    SageServerRequestId,
};
use sage_acp_protocol::intent::ExternalId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{
    HostCancelIntent, HostCloseIntent, HostError, HostPromptIntent, NativeRpcCompletionSink,
    PromptWrite, RuntimeEngine, RuntimeHost,
};
use sage_acp_store::{
    ActivateSessionCommand, AdapterTurnCursor, CompleteActivationCommand, PrepareTurnCommand,
    PrepareTurnStore as _, SendObservation, StartSessionCommand, TurnMutationCommand,
    activate_session, begin_send, complete_activation, start_session,
};
use sage_browser::BrowserMcpError;
use sage_host_protocol::event::{HostBrowserCommand, HostBrowserScope, HostEvent};
use sage_host_protocol::id::{HostId, RemoteServerKind};
use sage_host_protocol::rpc::{
    BrowserTabSyncEvent, HostBrowserFailure, HostBrowserResult, HostBrowserResultData, HostRequest,
    HostResponse, HostRpcError, RemoteBrowserTabState, WireBrowserPermissionChoice,
};
use sage_host_runtime::{
    HostBackend, HostRunMode, InProcessHostBackend, LocalHostEngine, validate_external_url,
};
use serde_json::{Value, json};
use uuid::Uuid;

struct NoopEngine;

impl RuntimeEngine for NoopEngine {
    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_native_rpc(
        &mut self,
        _: &sage_acp_core::NativeRpcIntent,
        _: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn prepare_prompt(
        &mut self,
        _: &HostPromptIntent,
    ) -> Result<sage_acp_protocol::contract::SageTurnId, HostError> {
        Err(HostError::State)
    }
    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        Err(HostError::State)
    }
    fn observe_send(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
        _: SendObservation,
    ) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn dispatch_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn accept_terminal(&mut self, _: &AdapterTurnCursor) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn converge_zero(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn finalize_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn shutdown(&mut self, _: Instant) -> Result<(), HostError> {
        Ok(())
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-rbrowser-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn send_mcp(client: &mut TcpStream, reader: &mut BufReader<TcpStream>, req: Value) -> Value {
    writeln!(client, "{req}").unwrap();
    client.flush().unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn call_rpc(
    engine: &LocalHostEngine,
    backend: &InProcessHostBackend,
    cid: &str,
    req: HostRequest,
) -> Result<HostResponse, HostRpcError> {
    engine.tokio_handle().block_on(backend.call(cid, req))
}

fn wait_perm(
    engine: &LocalHostEngine,
    backend: &InProcessHostBackend,
    pid: &str,
    cid: &str,
    seen: &std::collections::HashSet<SageServerRequestId>,
) -> SageServerRequestId {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let HostResponse::ChatPage(raw) = call_rpc(
            engine,
            backend,
            "c1",
            HostRequest::LoadChatPage {
                project_id: pid.into(),
                chat_id: cid.into(),
                cursor: None,
            },
        )
        .unwrap() else {
            panic!("expected ChatPage");
        };
        for item in raw.page_json["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|t| t["items"].as_array().into_iter().flatten())
        {
            let p = &item["payload"];
            if item["kind"] == "permissionRequest"
                && matches!(p["state"].as_str(), Some("received" | "asked"))
                && let Some(rid) = p["requestId"]
                    .as_str()
                    .and_then(|s| SageServerRequestId::parse(s).ok())
                && !seen.contains(&rid)
            {
                return rid;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permission"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn remote_browser_mcp_permission_ownership_takeover_disconnect_and_resync_contract() {
    let dir = TempDir::new("e2e");
    let workspace = dir.0.join("repo");
    std::fs::create_dir_all(&workspace).unwrap();

    // 1. URL validation rejects UNC, file://, userinfo, control chars, and >2048-byte URLs.
    for bad in [
        r"\\server\share\file.html",
        "file:///etc/passwd",
        "https://user:pass@example.com/",
        "https://example.com/\n",
        &format!("https://example.com/{}", "a".repeat(2050)),
    ] {
        assert!(validate_external_url(bad).is_err(), "must reject {bad:?}");
    }
    assert_eq!(
        validate_external_url("https://example.com/ok").unwrap(),
        "https://example.com/ok"
    );

    // 2. Open Daemon engine -> enables Browser MCP and prepares TCP McpAdmission across all OSes.
    let mode = HostRunMode::Daemon {
        idle_exit_secs: 0,
        started_by_us: false,
        server_kind: RemoteServerKind::Daemon,
    };
    let engine = Arc::new(LocalHostEngine::open_in(dir.0.join("profile"), mode).unwrap());
    let mut events_rx = engine.subscribe();
    let snap = engine.create_project(&workspace).unwrap();
    let pid = snap.project.unwrap().id;
    let cid = snap
        .active_tab_id
        .unwrap_or_else(|| engine.create_chat(&pid).unwrap());
    let pid_t = SageProjectId::parse(&pid).unwrap();
    let cid_t = SageChatId::parse(&cid).unwrap();
    let rev = engine
        .load_chat_page(&pid, &cid)
        .unwrap()
        .projection_revision;
    let now = sage_core::time::now_millis();

    let mut conn = engine.database().write_connection().unwrap();
    let started = start_session(
        &mut conn,
        StartSessionCommand::for_test(pid_t.clone(), cid_t.clone(), "rb")
            .revision(rev)
            .digest("31".repeat(32))
            .now(now),
    )
    .unwrap();
    let owner = RuntimeOwner {
        project_id: pid_t.clone(),
        chat_id: cid_t.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let _ = activate_session(
        &mut conn,
        ActivateSessionCommand {
            owner: owner.clone(),
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            artifact_digest: "32".repeat(32),
            now_millis: now,
        },
    )
    .unwrap();
    complete_activation(
        &mut conn,
        CompleteActivationCommand {
            owner: owner.clone(),
            binding_digest: "31".repeat(32),
            artifact_digest: "32".repeat(32),
            external_session_id: ExternalId::new("session", "rb-ext").unwrap(),
            capabilities_json: serde_json::to_string(
                &sage_acp_core::test_support::default_capabilities(),
            )
            .unwrap(),
            now_millis: now,
        },
    )
    .unwrap();
    drop(conn);

    let cmd = PrepareTurnCommand {
        owner: owner.clone(),
        project_generation: ProjectGeneration::ZERO,
        expected_projection_revision: engine
            .load_chat_page(&pid, &cid)
            .unwrap()
            .projection_revision,
        client_intent_id: ClientIntentId::new(),
        prompt: Prompt::new("prompt", "remote browser test").unwrap(),
        now_millis: now,
    };
    let turn_id = engine.database().acp_prepare_turn(cmd).unwrap().turn_id;
    let mut conn = engine.database().write_connection().unwrap();
    begin_send(
        &mut conn,
        TurnMutationCommand {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
            expected_revision: EntityRevision::ZERO,
            now_millis: now,
        },
    )
    .unwrap();
    drop(conn);

    let tree = engine.acp().reserve_tree_for_test(owner.clone());
    let _running = tree.reserve_turn().unwrap().bind(turn_id.clone()).unwrap();
    let rt_host = Arc::new(RuntimeHost::start(NoopEngine).unwrap());
    rt_host.activate(owner.clone()).unwrap();
    engine
        .acp()
        .install_runtime_for_test(owner.clone(), rt_host);

    let (admission, mut mcp_guard) = engine
        .acp()
        .browser_host()
        .expect("browser_host enabled in daemon mode")
        .prepare_browser_mcp(engine.database(), &owner)
        .unwrap();
    mcp_guard.commit();
    let envs = admission.wire()[0]["env"].as_array().unwrap().clone();
    let env_val = |k: &str| {
        envs.iter().find(|e| e["name"] == k).unwrap()["value"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    let mut client = TcpStream::connect(env_val("SAGE_BROWSER_MCP_ADDR")).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    writeln!(
        client,
        "{}",
        json!({"session_id": env_val("SAGE_BROWSER_MCP_SESSION"), "token": env_val("SAGE_BROWSER_MCP_TOKEN")})
    )
    .unwrap();
    client.flush().unwrap();
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert_eq!(ack.trim(), "OK");

    let backend = InProcessHostBackend::new(Arc::clone(&engine));
    assert_eq!(backend.host_id(), HostId::Local);

    // 3. No client attached -> openTab fails closed with Unavailable.
    let no_client = send_mcp(
        &mut client,
        &mut reader,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "openTab", "arguments": {"url": "https://example.com/"}}}),
    );
    assert_eq!(no_client["result"]["isError"], true);
    assert!(
        no_client["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );

    // 4. Attach c1 & c2; c1 owns tab-7; permission gate + ownership enforcement + reply.
    engine.connect_client("c1");
    engine.connect_client("c2");
    let tab7 = RemoteBrowserTabState {
        project_id: pid_t.clone(),
        chat_id: cid_t.clone(),
        tab_id: 7,
        tab_label: "browser-7".into(),
        url: "https://example.com/".into(),
        tab_revision: 1,
        user_control: false,
        owner_client_id: None,
    };
    call_rpc(
        &engine,
        &backend,
        "c1",
        HostRequest::BrowserTabSync {
            project_id: pid_t.clone(),
            chat_id: cid_t.clone(),
            event: BrowserTabSyncEvent::Attach {
                state: tab7.clone(),
            },
        },
    )
    .unwrap();
    assert!(engine.acp().browser_attachment(&pid_t, &cid_t).is_some());
    assert!(
        engine
            .acp()
            .current_browser_owner(&pid_t, &cid_t, &owner.session_id)
            .is_some()
    );

    let c2_takeover = call_rpc(
        &engine,
        &backend,
        "c2",
        HostRequest::BrowserTabSync {
            project_id: pid_t.clone(),
            chat_id: cid_t.clone(),
            event: BrowserTabSyncEvent::TakeOver {
                tab_label: "browser-7".into(),
            },
        },
    );
    assert!(matches!(
        c2_takeover,
        Err(HostRpcError::PermissionDenied { .. })
    ));

    let mcp_call = std::thread::spawn(move || {
        let resp = send_mcp(
            &mut client,
            &mut reader,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "snapshotPage", "arguments": {"scope": {"tabId": 7}}}}),
        );
        (client, reader, resp)
    });

    let mut seen_reqs = std::collections::HashSet::new();
    let perm_req_id = wait_perm(&engine, &backend, &pid, &cid, &seen_reqs);
    seen_reqs.insert(perm_req_id.clone());
    call_rpc(
        &engine,
        &backend,
        "c1",
        HostRequest::ResolveBrowserPermission {
            project_id: pid_t.clone(),
            chat_id: cid_t.clone(),
            session_id: owner.session_id.clone(),
            turn_id: turn_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            request_id: perm_req_id,
            choice: WireBrowserPermissionChoice::AllowOnce,
        },
    )
    .unwrap();

    let (call_id, cmd_owner) = loop {
        if let HostEvent::BrowserMcpCommand {
            call_id,
            owner: co,
            command,
        } = engine
            .tokio_handle()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), events_rx.recv()).await
            })
            .unwrap()
            .unwrap()
            .event
        {
            assert!(matches!(
                command.command,
                HostBrowserCommand::SnapshotPage {}
            ));
            break (call_id, co);
        }
    };
    assert_eq!(cmd_owner.client_id, "c1");

    let c2_err = call_rpc(
        &engine,
        &backend,
        "c2",
        HostRequest::BrowserMcpReply {
            call_id,
            outcome: Err(HostBrowserFailure::Denied),
            lease_sync: None,
        },
    );
    assert!(matches!(c2_err, Err(HostRpcError::PermissionDenied { .. })));

    call_rpc(
        &engine,
        &backend,
        "c1",
        HostRequest::BrowserMcpReply {
            call_id,
            outcome: Ok(HostBrowserResult {
                scope: HostBrowserScope {
                    session_id: owner.session_id.as_str().into(),
                    tab_id: 7,
                },
                result: HostBrowserResultData::SnapshotPage {
                    navigation_epoch: 1,
                    text: "ok-snap".into(),
                    nodes: vec![],
                },
            }),
            lease_sync: Some(tab7),
        },
    )
    .unwrap();
    let (mut client, mut reader, snap_resp) = mcp_call.join().unwrap();
    assert_eq!(snap_resp["result"]["isError"], false, "{snap_resp}");
    assert!(
        snap_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("ok-snap")
    );

    let unanswered = std::thread::spawn(move || {
        let ask = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "snapshotPage", "arguments": {"scope": {"tabId": 7}}}});
        let answer = send_mcp(&mut client, &mut reader, ask);
        (client, reader, answer)
    });
    let unanswered_id = wait_perm(&engine, &backend, &pid, &cid, &seen_reqs);
    seen_reqs.insert(unanswered_id.clone());
    let navigated = BrowserTabSyncEvent::Navigated {
        tab_id: 7,
        url: "https://example.com/away".into(),
        tab_revision: 2,
    };
    let moves_on = HostRequest::BrowserTabSync {
        project_id: pid_t.clone(),
        chat_id: cid_t.clone(),
        event: navigated,
    };
    call_rpc(&engine, &backend, "c1", moves_on).unwrap();
    let (mut client, mut reader, answer) = unanswered.join().unwrap();
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let page = HostRequest::LoadChatPage {
        project_id: pid.clone(),
        chat_id: cid.clone(),
        cursor: None,
    };
    let HostResponse::ChatPage(page) = call_rpc(&engine, &backend, "c1", page).unwrap() else {
        panic!("expected ChatPage");
    };
    let turns = page.page_json["turns"].as_array().unwrap().iter();
    let mut items = turns.flat_map(|turn| turn["items"].as_array().unwrap());
    let request = items.find(|item| item["payload"]["requestId"] == unanswered_id.as_str());
    assert_eq!(request.unwrap()["payload"]["state"], "cancelled");

    // Verify Navigated updates tab_revision + UserControl TakeOver/HandBack + mid-call disconnect -> OutcomeUnknown.
    for event in [
        BrowserTabSyncEvent::Navigated {
            tab_id: 7,
            url: "https://example.com/next".into(),
            tab_revision: 2,
        },
        BrowserTabSyncEvent::TakeOver {
            tab_label: "browser-7".into(),
        },
    ] {
        call_rpc(
            &engine,
            &backend,
            "c1",
            HostRequest::BrowserTabSync {
                project_id: pid_t.clone(),
                chat_id: cid_t.clone(),
                event,
            },
        )
        .unwrap();
    }
    let paused_call = std::thread::spawn(move || {
        let resp = send_mcp(
            &mut client,
            &mut reader,
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "snapshotPage", "arguments": {"scope": {"tabId": 7}}}}),
        );
        (client, reader, resp)
    });
    std::thread::sleep(Duration::from_millis(80));
    call_rpc(
        &engine,
        &backend,
        "c1",
        HostRequest::BrowserTabSync {
            project_id: pid_t.clone(),
            chat_id: cid_t.clone(),
            event: BrowserTabSyncEvent::HandBack {
                tab_label: "browser-7".into(),
            },
        },
    )
    .unwrap();

    let perm3_id = wait_perm(&engine, &backend, &pid, &cid, &seen_reqs);
    call_rpc(
        &engine,
        &backend,
        "c1",
        HostRequest::ResolveBrowserPermission {
            project_id: pid_t.clone(),
            chat_id: cid_t.clone(),
            session_id: owner.session_id.clone(),
            turn_id,
            runtime_epoch: owner.runtime_epoch,
            request_id: perm3_id,
            choice: WireBrowserPermissionChoice::AllowOnce,
        },
    )
    .unwrap();
    loop {
        if let HostEvent::BrowserMcpCommand { .. } = engine
            .tokio_handle()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), events_rx.recv()).await
            })
            .unwrap()
            .unwrap()
            .event
        {
            break;
        }
    }
    engine.disconnect_client("c1");
    let (mut client, mut reader, mid_disc) = paused_call.join().unwrap();
    assert_eq!(mid_disc["result"]["isError"], true);
    assert!(
        mid_disc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("outcome is unknown")
    );

    // Unauthorized c2 TakeOver must not have overwritten turn_client_owners (c1 offline -> Unavailable).
    let after_unauth = send_mcp(
        &mut client,
        &mut reader,
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "openTab", "arguments": {"url": "https://example.com/after"}}}),
    );
    assert_eq!(after_unauth["result"]["isError"], true);
    assert!(
        after_unauth["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );

    // 5. ResyncSnapshot includes active_browser_tabs for orphaned tab reconciliation.
    let HostResponse::ResyncSnapshot(resync) = call_rpc(
        &engine,
        &backend,
        "c2",
        HostRequest::ResyncSnapshot {
            active_project_id: Some(pid),
            visible_chat_ids: vec![cid],
        },
    )
    .unwrap() else {
        panic!("expected ResyncSnapshot");
    };
    assert_eq!(resync.active_browser_tabs.len(), 1);
    assert_eq!(
        (
            resync.active_browser_tabs[0].tab_id,
            resync.active_browser_tabs[0].tab_revision
        ),
        (7, 2)
    );

    let _ = BrowserMcpError::Unavailable;
    engine.shutdown_blocking();
}
