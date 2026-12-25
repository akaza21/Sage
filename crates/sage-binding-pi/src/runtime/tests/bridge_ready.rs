use super::*;
use sage_acp_core::AdapterEgress;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision, ConfigValue},
};

#[test]
fn missing_or_mismatched_bridge_handshake_fails_closed_before_initialization() {
    for announcement in [
        None,
        Some(json!({"type":"extension_ui_request","method":"setStatus",
        "statusKey":"sage.pi.ready.v1","statusText":"{\"version\":1,\"digest\":\"wrong\"}"})),
    ] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut runtime = fixture_runtime(99);
        runtime.enable_bridge(sage_workspace::Workspace::open("project", "root-pi", root).unwrap());
        if let Some(value) = announcement {
            let error = runtime
                .ingest(&frame(value), &Mapper)
                .err()
                .expect("reject digest");
            assert!(error.to_string().contains("approval bridge"));
        } else {
            let initialize = runtime.command(AdapterCommand::Initialize).unwrap();
            let sent = deliver(&mut runtime, initialize);
            let error = runtime
                .ingest(&response(&sent, json!({})), &Mapper)
                .err()
                .expect("missing handshake");
            assert!(error.to_string().contains("approval bridge"));
        }
        assert!(
            runtime
                .command(prompt_command(
                    "hello",
                    "blocked",
                    SessionAccessMode::ReadOnly
                ))
                .is_err()
        );
    }
}

fn model(provider: &str, id: &str) -> Value {
    json!({"provider":provider,"id":id,"name":id,"reasoning":true,"contextWindow":200000})
}

fn state(model: Value) -> Value {
    json!({"model":model,"thinkingLevel":"high","isStreaming":false,"autoCompactionEnabled":true})
}

fn choose_model(runtime: &mut PiRuntime, choice: &str) -> Value {
    let intent = ConfigIntent {
        owner: RuntimeOwner {
            project_id: SageProjectId::parse("project").unwrap(),
            chat_id: SageChatId::parse("chat").unwrap(),
            session_id: SageAgentSessionId::parse("session-pi-51").unwrap(),
            runtime_epoch: RuntimeEpoch::new(51).unwrap(),
        },
        expected_config_revision: ConfigRevision::first(),
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", "pi.model").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("value", choice).unwrap(),
            },
        },
    };
    let set_model = runtime.configure(&intent).unwrap().unwrap();
    deliver(runtime, set_model)
}

fn announce_sonnet(runtime: &mut PiRuntime) {
    let status = json!({"type":"extension_ui_request","method":"setStatus",
        "statusKey":"sage.pi.model.v1",
        "statusText":"{\"version\":1,\"provider\":\"anthropic\",\"id\":\"sonnet\"}"});
    assert!(feed(runtime, status, "model status").egress().is_empty());
}

fn send_idle(runtime: &mut PiRuntime, egress: AdapterEgress, expected: &str) -> Value {
    assert!(egress.token().idle_writable(), "{expected}");
    let sent = request(&egress);
    assert_eq!(sent["type"], expected);
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .expect("direct write");
    sent
}

fn next_idle(runtime: &mut PiRuntime, sent: &Value, data: Value, expected: &str) -> Value {
    let batch = respond(runtime, sent, data, expected);
    let Ok([egress]) = <[AdapterEgress; 1]>::try_from(batch.into_parts().1) else {
        panic!("one follow-up request: {expected}");
    };
    send_idle(runtime, egress, expected)
}

fn assert_hydrated(runtime: &mut PiRuntime) {
    assert!(!runtime.config_pending() && !runtime.config_hydrating());
    assert!(runtime.model_config_hydration().unwrap().is_none());
    let config = runtime.session_config().unwrap();
    assert!(config.unreported.as_slice().is_empty());
}

#[test]
fn idle_thinking_hydration_survives_model_switches_and_failed_level_replies() {
    const LEVELS: &str = "get_available_thinking_levels";
    let gpt = model("openai", "gpt");
    let sonnet = model("anthropic", "sonnet");
    let models = json!({"models":[gpt, sonnet]});
    let levels = json!({"levels":["low","medium","high"]});
    let mut runtime = fixture_runtime(51);
    let initialize = runtime.command(AdapterCommand::Initialize).unwrap();
    let sent = deliver(&mut runtime, initialize);
    let batch = respond(&mut runtime, &sent, state(gpt.clone()), "state");
    let sent = deliver(&mut runtime, batch.into_parts().1.remove(0));
    respond(&mut runtime, &sent, models.clone(), "models");
    let open = AdapterCommand::NewSession {
        native_root: r"C:\repo".into(),
        model: None,
    };
    let open = runtime.command(open).unwrap();
    let sent = deliver(&mut runtime, open);
    respond(&mut runtime, &sent, opened(), "session");

    let config = runtime.session_config().expect("session config");
    let unreported = config.unreported.as_slice().iter();
    let unreported: Vec<_> = unreported.map(|key| key.as_str().to_owned()).collect();
    assert!(unreported.contains(&"pi.thinking".to_owned()));
    assert!(unreported.contains(&"effort".to_owned()));
    assert!(runtime.config_hydrating());
    let get_state = runtime.model_config_hydration().unwrap().unwrap();
    let sent = send_idle(&mut runtime, get_state, "get_state");
    let sent = next_idle(&mut runtime, &sent, state(gpt.clone()), LEVELS);
    respond(&mut runtime, &sent, levels.clone(), "levels");
    assert_hydrated(&mut runtime);
    let config = runtime.session_config().unwrap();
    let mut options = config.config_options.as_slice().iter();
    assert!(options.any(|option| option.id.as_str() == "pi.thinking"));

    let sent = choose_model(&mut runtime, "anthropic:sonnet");
    announce_sonnet(&mut runtime);
    let sent = next_idle(&mut runtime, &sent, sonnet.clone(), "get_state");
    let sent = next_idle(&mut runtime, &sent, state(sonnet.clone()), LEVELS);
    respond(&mut runtime, &sent, levels, "levels");
    assert_hydrated(&mut runtime);

    let sent = choose_model(&mut runtime, "anthropic:sonnet");
    let sent = next_idle(&mut runtime, &sent, sonnet.clone(), "get_state");
    let sent = next_idle(&mut runtime, &sent, state(sonnet.clone()), LEVELS);
    let failed = json!({"type":"response","id":sent["id"],"command":LEVELS,"success":false,
        "error":"unsupported"});
    let failed = feed(&mut runtime, failed, "failed levels settle");
    assert!(matches!(failed.events(), [AdapterEvent::IgnoredDuplicate]));
    assert_hydrated(&mut runtime);

    let sent = choose_model(&mut runtime, "openai:gpt");
    announce_sonnet(&mut runtime);
    let sent = next_idle(&mut runtime, &sent, gpt, "get_state");
    let sent = next_idle(&mut runtime, &sent, state(sonnet), "get_available_models");
    let refreshed = respond(&mut runtime, &sent, models, "models after a disagreement");
    assert!(matches!(
        refreshed.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    let sent = send_idle(&mut runtime, refreshed.into_parts().1.remove(0), LEVELS);
    let malformed = json!({"levels":["not-a-valid-level"]});
    let malformed = respond(&mut runtime, &sent, malformed, "malformed levels settle");
    assert!(matches!(
        malformed.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    assert_hydrated(&mut runtime);
}
