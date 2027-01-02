use std::{fs, path::Path, sync::Arc};

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution, Frame, HarnessAdapter,
    IncrementalFrameDecoder, InstalledHarness, McpAdmission, NativeRpcReply, NativeRuntime,
    NoResources, RuntimeFactory, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId, SageTurnId,
    },
    intent::{ExternalId, RewindCapability, RewindEffects, RewindTargets},
    session_control::{ConversationTarget, SessionControl},
};
use sage_binding_acp::{
    AntigravityBindingRegistration, StandardAcpEvent, StandardAcpRuntimeFactory,
    StandardAcpTranslator, profile_for,
};
use sage_project::ProjectRootAuthority;
use sage_test_support::temp_dir::TestTempDir;

const SESSION: &str = "agy-sess-1";

fn make_runtime(label: &str) -> (TestTempDir, NativeRuntime) {
    let dir = TestTempDir::new_canonical(&format!("sage-acp-rewind-{label}"));
    let root = dir.path().to_path_buf();
    let exe = root.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    fs::write(&exe, b"synthetic-agy").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let reg = Arc::new(AntigravityBindingRegistration::startup());
    reg.apply_discovery(Some(&InstalledHarness {
        id: "antigravity",
        executable: exe,
        version: Some("1.5.30".into()),
    }));
    let authority = ProjectRootAuthority::for_test(
        SageProjectId::parse(format!("project-{label}")).unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-{label}")).unwrap(),
        &root,
    )
    .unwrap();
    let source: Arc<dyn sage_binding_acp::StandardAcpBindingSource> =
        Arc::clone(&reg) as Arc<dyn sage_binding_acp::StandardAcpBindingSource>;
    let factory = StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
        source,
        reg.admitted().unwrap(),
        authority,
        Vec::new(),
        McpAdmission::default(),
    );
    let rt = Box::new(factory)
        .construct(
            RuntimeEpoch::new(1).unwrap(),
            SageAgentSessionId::parse(format!("session-{label}")).unwrap(),
        )
        .unwrap();
    (dir, rt)
}

fn frame(value: Value) -> Frame {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    IncrementalFrameDecoder::new()
        .push_chunk(&bytes)
        .unwrap()
        .unwrap()
}

fn send(rt: &mut NativeRuntime, egress: AdapterEgress) -> Value {
    let wire = serde_json::from_slice(egress.frame().payload()).unwrap();
    let tok = egress.into_token();
    rt.resolve_egress(tok.clone(), EgressResolution::Queued)
        .unwrap();
    rt.resolve_egress(tok, EgressResolution::Written).unwrap();
    wire
}

fn open(rt: &mut NativeRuntime, root: &Path, session_caps: Value) -> Value {
    let init_egress = rt.command(AdapterCommand::Initialize).unwrap();
    let init = send(rt, init_egress);
    let init_ok = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
        "agentCapabilities":{"sessionCapabilities":session_caps}}});
    rt.ingest(&frame(init_ok), &NoResources).unwrap();
    let open_cmd = AdapterCommand::NewSession {
        native_root: root.to_string_lossy().into_owned(),
        model: None,
    };
    let open_egress = rt.command(open_cmd).unwrap();
    let _ = send(rt, open_egress);
    let ready = json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":SESSION,
        "modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Ask"}]}}});
    rt.ingest(&frame(ready), &NoResources).unwrap();
    init
}

fn run_turn(rt: &mut NativeRuntime, msg_id: &str, updates: &[Value]) -> Option<ExternalId> {
    let prompt = rt
        .command(prompt_command("hi", msg_id, SessionAccessMode::Ask))
        .unwrap();
    let id = send(rt, prompt)["id"].as_u64().unwrap();
    for upd in updates {
        let note = json!({"jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":SESSION,"update":upd}});
        rt.ingest(&frame(note), &NoResources).unwrap();
    }
    let done = json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}});
    rt.ingest(&frame(done), &NoResources).unwrap();
    rt.take_turn_native_target()
}

fn target(inc: Option<&str>, prev: Option<&str>) -> ConversationTarget {
    let ext = |id| ExternalId::new("nativeTurnId", id).unwrap();
    ConversationTarget {
        turn_id: SageTurnId::new(),
        native_turn_id: None,
        inclusive_native_turn_id: inc.map(ext),
        previous_inclusive_native_turn_id: prev.map(ext),
        following_messages: 0,
        prompt_digest: None,
    }
}

#[test]
fn protocol_fork_negotiation_cursor_capture_and_rewind_contracts() {
    let fork_rewind = RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: false,
            file_preview: false,
        },
        targets: RewindTargets::AnyTurn,
        fork_at: true,
        on_resume: false,
        runtime_checkpoint: false,
        fork_latest: false,
        fork_rebind: true,
    };
    for (label, caps, expected) in [
        ("no-fork", json!({"close":{}}), RewindCapability::default()),
        ("with-fork", json!({"fork":{},"close":{}}), fork_rewind),
    ] {
        let (dir, mut rt) = make_runtime(label);
        let init = open(&mut rt, dir.path(), caps);
        assert_eq!(
            init["params"]["clientCapabilities"]["session"]["cursors"],
            json!({})
        );
        assert_eq!(rt.capabilities().unwrap().rewind, expected, "{label}");
        assert!(!rt.turn_id_is_native_target());
        if !expected.fork_at {
            assert_eq!(
                rt.fork_session().err(),
                Some(AdapterRuntimeError::UnsupportedCommand)
            );
        }
    }

    // 1.5.23..1.5.27 graceful latest-only degradation + 1.5.28+ messageId + cursor_update + T0.
    let (dir, mut rt) = make_runtime("flow");
    open(&mut rt, dir.path(), json!({"fork":{},"close":{}}));
    let plain = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"a"}});
    assert_eq!(run_turn(&mut rt, "m1", &[plain]), None);

    let latest_egress = rt.fork_session().unwrap();
    let latest = send(&mut rt, latest_egress);
    assert!(latest["params"].get("_meta").is_none() && latest["params"].get("cursorId").is_none());
    let ok = json!({"jsonrpc":"2.0","id":latest["id"],"result":{"sessionId":"fork-1"}});
    rt.ingest(&frame(ok), &NoResources).unwrap();
    assert_eq!(
        rt.take_native_rpc_reply(),
        Some(NativeRpcReply::Forked(
            ExternalId::new("externalSessionId", "fork-1").unwrap()
        ))
    );
    assert!(rt.answered_control(&SessionControl::ForkAt {
        target: target(None, None)
    }));
    assert_eq!(rt.take_native_rpc_reply(), Some(NativeRpcReply::Rejected));

    let step = run_turn(
        &mut rt,
        "m2",
        &[
            json!({"sessionUpdate":"agent_thought_chunk","messageId":"step-1","content":{"type":"text","text":"t"}}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"step-7","content":{"type":"text","text":"b"}}),
        ],
    );
    assert_eq!(step.as_ref().map(ExternalId::as_str), Some("step-7"));

    let fork_err_egress = rt
        .session_control(&SessionControl::ForkAt {
            target: target(Some("step-7"), None),
        })
        .unwrap();
    let fork_err = send(&mut rt, fork_err_egress);
    assert_eq!(
        fork_err["params"]["_meta"]["jetbrains"]["air"]["fork"],
        json!({"version":1,"messageId":"step-7"})
    );
    let err = json!({"jsonrpc":"2.0","id":fork_err["id"],"error":{"code":-32602,"message":"bad"}});
    rt.ingest(&frame(err), &NoResources).unwrap();
    assert_eq!(rt.take_native_rpc_reply(), Some(NativeRpcReply::Rejected));

    for (cut, expect_meta, expect_cursor, new_id) in [
        ("step-7", Some("step-7"), None, "rw-step"),
        ("cursor:cur-9", None, Some("cur-9"), "rw-cur"),
    ] {
        let req_egress = rt
            .session_control(&SessionControl::RewindConversation {
                before: target(None, Some(cut)),
            })
            .unwrap();
        let req = send(&mut rt, req_egress);
        assert_eq!(
            req["params"]["_meta"]["jetbrains"]["air"]["fork"]["messageId"].as_str(),
            expect_meta
        );
        assert_eq!(req["params"]["cursorId"].as_str(), expect_cursor);
        let rep = json!({"jsonrpc":"2.0","id":req["id"],"result":{"sessionId":new_id}});
        rt.ingest(&frame(rep), &NoResources).unwrap();
        assert_eq!(
            rt.take_native_rpc_reply(),
            Some(NativeRpcReply::RewoundTo(
                ExternalId::new("externalSessionId", new_id).unwrap()
            ))
        );
    }

    let cur = run_turn(
        &mut rt,
        "m3",
        &[
            json!({"sessionUpdate":"agent_message_chunk","messageId":"step-12","content":{"type":"text","text":"c"}}),
            json!({"sessionUpdate":"cursor_update","cursorId":"cur-9","capabilities":{"fork":true}}),
        ],
    );
    assert_eq!(cur.as_ref().map(ExternalId::as_str), Some("cursor:cur-9"));
    assert!(rt.answered_control(&SessionControl::RewindConversation {
        before: target(None, None)
    }));
    assert_eq!(
        rt.take_native_rpc_reply(),
        Some(NativeRpcReply::Controlled(None))
    );

    let mut tr = StandardAcpTranslator::new(profile_for("antigravity").unwrap(), SESSION).unwrap();
    tr.begin_prompt("p1").unwrap();
    let evs = tr
        .translate_notification_value(
            json!({"jsonrpc":"2.0","method":"session/update",
        "params":{"sessionId":SESSION,"update":{"sessionUpdate":"cursor_update",
        "cursorId":"cur-42","capabilities":{"fork":{}}}}}),
            &NoResources,
        )
        .unwrap();
    assert!(
        evs.iter().any(
            |e| matches!(e, StandardAcpEvent::NativeTurn(id) if id.as_str() == "cursor:cur-42")
        )
    );
    tr.translate_prompt_result_value(
        json!({"jsonrpc":"2.0","id":"p1","result":{"stopReason":"end_turn"}}),
    )
    .unwrap();
    assert_eq!(
        tr.completed_fork_cursor().map(ExternalId::as_str),
        Some("cursor:cur-42")
    );
}
