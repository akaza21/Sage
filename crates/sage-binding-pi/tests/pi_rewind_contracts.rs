use std::fs;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterEvent, EgressResolution, Frame, HarnessAdapter,
    IncrementalFrameDecoder, NativeRpcReply, NoResources, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RuntimeEpoch, SageAgentSessionId, SageTurnId},
    intent::{ExternalId, RewindTargets},
    lifecycle::TurnState,
    session_control::{ConversationTarget, SessionControl},
};
use sage_binding_pi::PiRuntime;
use sage_test_support::temp_dir::TestTempDir;

fn frame(value: Value) -> Frame {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    IncrementalFrameDecoder::new()
        .push_chunk(&bytes)
        .unwrap()
        .unwrap()
}

fn deliver(rt: &mut PiRuntime, egress: AdapterEgress) -> Value {
    let wire = serde_json::from_slice(egress.frame().payload()).unwrap();
    let tok = egress.into_token();
    rt.resolve_egress(tok.clone(), EgressResolution::Queued)
        .unwrap();
    rt.resolve_egress(tok, EgressResolution::Written).unwrap();
    wire
}

fn reply(req: &Value, data: Value) -> Frame {
    frame(
        json!({"type":"response","id":req["id"],"command":req["type"],"success":true,"data":data}),
    )
}

fn step(rt: &mut PiRuntime, req: &Value, data: Value) -> Option<Value> {
    let mut egress = rt
        .ingest(&reply(req, data), &NoResources)
        .unwrap()
        .into_parts()
        .1;
    assert!(egress.len() <= 1);
    egress.pop().map(|next| deliver(rt, next))
}

fn init_pi(rt: &mut PiRuntime, session_file: &str) {
    let init_egress = rt.command(AdapterCommand::Initialize).unwrap();
    let st = deliver(rt, init_egress);
    let models = step(
        rt,
        &st,
        json!({
            "model":{"provider":"openai","id":"gpt","name":"GPT"},
            "thinkingLevel":"high","sessionFile":session_file
        }),
    )
    .unwrap();
    rt.ingest(&reply(&models, json!({"models":[{"provider":"openai","id":"gpt","name":"GPT","contextWindow":200000}]})), &NoResources).unwrap();
    let open_egress = rt
        .command(AdapterCommand::NewSession {
            native_root: "/tmp/repo".into(),
            model: None,
        })
        .unwrap();
    let open = deliver(rt, open_egress);
    rt.ingest(
        &reply(&open, json!({"sessionFile":session_file})),
        &NoResources,
    )
    .unwrap();
    let lv_egress = rt.begin_thinking_discovery().unwrap();
    let lv = deliver(rt, lv_egress);
    rt.ingest(&reply(&lv, json!({"levels":["off","high"]})), &NoResources)
        .unwrap();
}

#[test]
fn pi_in_place_rewind_and_active_branch_entry_id_capture_contracts() {
    let dir = TestTempDir::new("sage-pi-rewind-contract");
    let home = dir.join("2026-11-11T10-00-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f4a5b.jsonl");
    let rewound = dir.join("2026-11-11T10-05-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f9999.jsonl");
    let empty_t0 = dir.join("2026-11-11T10-06-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f0000.jsonl");
    let rows = [
        json!({"type":"session","version":3,"id":"s1","cwd":"/tmp/repo"}),
        json!({"type":"message","id":"u1","parentId":null,"message":{"role":"user","content":[]}}),
        json!({"type":"message","id":"a1","parentId":"u1","message":{"role":"assistant","content":[]}}),
        json!({"type":"message","id":"u2_old","parentId":"a1","message":{"role":"user","content":[]}}),
        json!({"type":"message","id":"a2_old","parentId":"u2_old","message":{"role":"assistant","content":[]}}),
        json!({"type":"message","id":"u2_new","parentId":"a1","message":{"role":"user","content":[]}}),
        json!({"type":"message","id":"a2_tool","parentId":"u2_new","message":{"role":"assistant","content":[]}}),
        json!({"type":"message","id":"tr1","parentId":"a2_tool","message":{"role":"toolResult","content":[]}}),
        json!({"type":"message","id":"a2_final","parentId":"tr1","message":{"role":"assistant","content":[]}}),
    ];
    fs::write(
        &home,
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();

    let mut rt = PiRuntime::from_native_binding(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-pi-rewind").unwrap(),
    );
    init_pi(&mut rt, home.to_str().unwrap());
    let caps = rt.capabilities().unwrap();
    assert!(caps.rewind.effects.conversation && caps.rewind.fork_at && caps.rewind.fork_rebind);
    assert!(!caps.rewind.on_resume && caps.rewind.targets == RewindTargets::AnyUserMessage);
    assert!(!rt.turn_id_is_native_target());

    let p_egress = rt
        .command(prompt_command("second", "c2", SessionAccessMode::Ask))
        .unwrap();
    let p = deliver(&mut rt, p_egress);
    rt.ingest(&reply(&p, Value::Null), &NoResources).unwrap();
    rt.ingest(&frame(json!({"type":"agent_start"})), &NoResources)
        .unwrap();
    rt.ingest(
        &frame(json!({"type":"agent_end","messages":[]})),
        &NoResources,
    )
    .unwrap();
    let end = rt
        .ingest(&frame(json!({"type":"agent_settled"})), &NoResources)
        .unwrap();
    assert!(end.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }
    )));
    assert_eq!(
        rt.take_turn_native_target()
            .as_ref()
            .map(ExternalId::as_str),
        Some("u2_new")
    );

    // Rewind T1 -> stays on truncated file (no switch_session back) and returns RewoundTo.
    let target_t1 = ConversationTarget {
        turn_id: SageTurnId::new(),
        native_turn_id: Some(ExternalId::new("entryId", "u2_new").unwrap()),
        inclusive_native_turn_id: None,
        previous_inclusive_native_turn_id: None,
        following_messages: 0,
        prompt_digest: None,
    };
    let r1_egress = rt
        .session_control(&SessionControl::RewindConversation { before: target_t1 })
        .unwrap();
    let r1 = deliver(&mut rt, r1_egress);
    assert_eq!(r1["type"], "get_fork_messages");
    let r2 = step(
        &mut rt,
        &r1,
        json!({"messages":[{"entryId":"u1","text":"first"},{"entryId":"u2_new","text":"second"}]}),
    )
    .unwrap();
    assert_eq!(
        (r2["type"].as_str(), r2["entryId"].as_str()),
        (Some("fork"), Some("u2_new"))
    );
    let r3 = step(&mut rt, &r2, json!({"text":"second","cancelled":false})).unwrap();
    assert_eq!(r3["type"], "get_state");
    fs::write(&rewound, format!("{}\n{}\n", json!({"type":"session","version":3,"id":"s2"}),
        json!({"type":"message","id":"u1","parentId":null,"message":{"role":"user","content":[]}}))).unwrap();
    assert!(
        step(
            &mut rt,
            &r3,
            json!({"sessionFile":rewound.to_str().unwrap()})
        )
        .is_none()
    );
    assert_eq!(
        rt.take_native_rpc_reply(),
        Some(NativeRpcReply::RewoundTo(
            ExternalId::new(
                "externalSessionId",
                "2026-11-11T10-05-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f9999"
            )
            .unwrap()
        ))
    );

    // Follow-up T0 rewind on truncated session -> header-only file yields Controlled(None) Restart.
    let target_t0 = ConversationTarget {
        turn_id: SageTurnId::new(),
        native_turn_id: None,
        inclusive_native_turn_id: None,
        previous_inclusive_native_turn_id: None,
        following_messages: 0,
        prompt_digest: Some(Sha256::digest("first").into()),
    };
    let t1_egress = rt
        .session_control(&SessionControl::RewindConversation { before: target_t0 })
        .unwrap();
    let t1 = deliver(&mut rt, t1_egress);
    let t2 = step(
        &mut rt,
        &t1,
        json!({"messages":[{"entryId":"u1","text":"first"}]}),
    )
    .unwrap();
    assert_eq!(t2["entryId"], "u1");
    let t3 = step(&mut rt, &t2, json!({"text":"first","cancelled":false})).unwrap();
    fs::write(
        &empty_t0,
        format!("{}\n", json!({"type":"session","version":3,"id":"s3"})),
    )
    .unwrap();
    assert!(
        step(
            &mut rt,
            &t3,
            json!({"sessionFile":empty_t0.to_str().unwrap()})
        )
        .is_none()
    );
    assert_eq!(
        rt.take_native_rpc_reply(),
        Some(NativeRpcReply::Controlled(None))
    );
}
