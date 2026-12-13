use super::*;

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
                .command(sage_acp_core::test_support::prompt_command(
                    "hello",
                    "blocked",
                    sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                ))
                .is_err()
        );
    }
}

#[test]
fn idle_thinking_hydration_survives_open_model_select_before_reply_and_same_model_switch() {
    use sage_acp_protocol::{
        contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
        scheduler::RuntimeOwner,
        session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision, ConfigValue},
    };

    let mut runtime = fixture_runtime(51);
    // Initialize with TWO reasoning models so switching openai:gpt -> anthropic:claude-sonnet-4
    // exercises a real model change (locking in P0-A when `sage.pi.model.v1` precedes `set_model`).
    let init_state = runtime.command(AdapterCommand::Initialize).unwrap();
    let init_state_req = deliver(&mut runtime, init_state);
    let init_batch = runtime
        .ingest(
            &response(
                &init_state_req,
                json!({"model":{"provider":"openai","id":"gpt","name":"GPT","reasoning":true},"thinkingLevel":"high"}),
            ),
            &Mapper,
        )
        .unwrap();
    let init_models = init_batch.into_parts().1.remove(0);
    let init_models_req = deliver(&mut runtime, init_models);
    runtime
        .ingest(
            &response(
                &init_models_req,
                json!({"models":[
                    {"provider":"openai","id":"gpt","name":"GPT","reasoning":true,"contextWindow":200000},
                    {"provider":"anthropic","id":"claude-sonnet-4","name":"Sonnet","reasoning":true,"contextWindow":200000}
                ]}),
            ),
            &Mapper,
        )
        .unwrap();
    let open = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: None,
        })
        .expect("new session");
    let open_req = deliver(&mut runtime, open);
    let open_batch = runtime
        .ingest(&response(&open_req, opened()), &Mapper)
        .expect("session opened");
    assert!(matches!(
        open_batch.events(),
        [AdapterEvent::SessionReady { .. }]
    ));
    assert!(open_batch.egress().is_empty());

    // 1. After open, unreported holds both `pi.thinking` and `effort`, and hydration emits idle-writable get_state -> levels.
    let cfg = runtime.session_config().expect("session config");
    assert!(
        cfg.unreported
            .as_slice()
            .iter()
            .any(|k| k.as_str() == "pi.thinking")
    );
    assert!(
        cfg.unreported
            .as_slice()
            .iter()
            .any(|k| k.as_str() == "effort")
    );
    assert!(runtime.config_hydrating());

    let get_state = runtime
        .model_config_hydration()
        .expect("hydration")
        .expect("get_state egress");
    assert!(get_state.token().idle_writable());
    let state_req = request(&get_state);
    assert_eq!(state_req["type"], "get_state");
    runtime
        .resolve_egress(get_state.into_token(), EgressResolution::Written)
        .expect("direct written");
    let state_batch = runtime
        .ingest(
            &response(
                &state_req,
                json!({
                    "model":{"provider":"openai","id":"gpt","name":"GPT","reasoning":true},
                    "thinkingLevel":"medium",
                    "isStreaming":false,
                    "autoCompactionEnabled":true
                }),
            ),
            &Mapper,
        )
        .expect("state reply");
    assert_eq!(state_batch.egress().len(), 1);
    let levels_egress = state_batch.into_parts().1.remove(0);
    assert!(levels_egress.token().idle_writable());
    let levels_req = request(&levels_egress);
    assert_eq!(levels_req["type"], "get_available_thinking_levels");
    runtime
        .resolve_egress(levels_egress.into_token(), EgressResolution::Written)
        .expect("direct written levels");
    runtime
        .ingest(
            &response(&levels_req, json!({"levels":["low","medium","high"]})),
            &Mapper,
        )
        .expect("levels reply");
    assert!(!runtime.config_hydrating());
    assert!(!runtime.config_pending());
    assert!(
        runtime
            .session_config()
            .unwrap()
            .config_options
            .as_slice()
            .iter()
            .any(|o| o.id.as_str() == "pi.thinking")
    );

    // 2. Real model switch (`openai:gpt` -> `anthropic:claude-sonnet-4`) with `sage.pi.model.v1` before
    //    `set_model` reply (P0-A), then same-model switch without status, plus idle RPC error settlement.
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse("project").unwrap(),
        chat_id: SageChatId::parse("chat").unwrap(),
        session_id: SageAgentSessionId::parse("session-pi-51").unwrap(),
        runtime_epoch: RuntimeEpoch::new(51).unwrap(),
    };
    for (emit_status_first, fail_levels) in [(true, false), (false, true)] {
        let intent = ConfigIntent {
            owner: owner.clone(),
            expected_config_revision: ConfigRevision::first(),
            mutation: ConfigMutation::Option {
                config_id: ConfigId::new("configId", "pi.model").unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("value", "anthropic:claude-sonnet-4").unwrap(),
                },
            },
        };
        let set_model = runtime.configure(&intent).unwrap().unwrap();
        let set_req = deliver(&mut runtime, set_model);
        if emit_status_first {
            let status_batch = runtime
                .ingest(
                    &frame(json!({
                        "type":"extension_ui_request",
                        "method":"setStatus",
                        "statusKey":"sage.pi.model.v1",
                        "statusText":"{\"version\":1,\"provider\":\"anthropic\",\"id\":\"claude-sonnet-4\"}"
                    })),
                    &Mapper,
                )
                .expect("status during set_model");
            assert!(status_batch.egress().is_empty());
        }
        let reply_batch = runtime
            .ingest(
                &response(
                    &set_req,
                    json!({"provider":"anthropic","id":"claude-sonnet-4","name":"Sonnet","reasoning":true}),
                ),
                &Mapper,
            )
            .expect("set_model reply");
        assert_eq!(reply_batch.egress().len(), 1);
        let follow_state = reply_batch.into_parts().1.remove(0);
        assert!(follow_state.token().idle_writable());
        let follow_req = request(&follow_state);
        assert_eq!(follow_req["type"], "get_state");
        runtime
            .resolve_egress(follow_state.into_token(), EgressResolution::Written)
            .unwrap();
        let st_batch = runtime
            .ingest(
                &response(
                    &follow_req,
                    json!({
                        "model":{"provider":"anthropic","id":"claude-sonnet-4","name":"Sonnet","reasoning":true},
                        "thinkingLevel":"high",
                        "isStreaming":false,
                        "autoCompactionEnabled":true
                    }),
                ),
                &Mapper,
            )
            .unwrap();
        let lv_egress = st_batch.into_parts().1.remove(0);
        assert!(lv_egress.token().idle_writable());
        let lv_req = request(&lv_egress);
        runtime
            .resolve_egress(lv_egress.into_token(), EgressResolution::Written)
            .unwrap();
        if fail_levels {
            let err_batch = runtime
                .ingest(
                    &frame(json!({
                        "type":"response",
                        "id":lv_req["id"],
                        "command":"get_available_thinking_levels",
                        "success":false,
                        "error":"unsupported"
                    })),
                    &Mapper,
                )
                .expect("idle levels error settles");
            assert!(matches!(
                err_batch.events(),
                [AdapterEvent::IgnoredDuplicate]
            ));
            assert!(runtime.model_config_hydration().unwrap().is_none());
            assert!(
                runtime
                    .session_config()
                    .unwrap()
                    .unreported
                    .as_slice()
                    .is_empty()
            );
        } else {
            runtime
                .ingest(
                    &response(&lv_req, json!({"levels":["low","medium","high"]})),
                    &Mapper,
                )
                .unwrap();
        }
        assert!(!runtime.config_pending());
        assert!(!runtime.config_hydrating());
    }

    // 3. Post-init RefreshModels (`model_disagreed` -> RefreshConfiguration -> RefreshModels)
    //    must emit `IgnoredDuplicate` (not `Models`) so idle pumps accept it cleanly.
    let disagree_intent = ConfigIntent {
        owner,
        expected_config_revision: ConfigRevision::first(),
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", "pi.model").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("value", "openai:gpt").unwrap(),
            },
        },
    };
    let set_model = runtime.configure(&disagree_intent).unwrap().unwrap();
    let set_req = deliver(&mut runtime, set_model);
    let _ = runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request",
                "method":"setStatus",
                "statusKey":"sage.pi.model.v1",
                "statusText":"{\"version\":1,\"provider\":\"anthropic\",\"id\":\"claude-sonnet-4\"}"
            })),
            &Mapper,
        )
        .unwrap();
    let disagree_batch = runtime
        .ingest(
            &response(
                &set_req,
                json!({"provider":"openai","id":"gpt","name":"GPT","reasoning":true}),
            ),
            &Mapper,
        )
        .unwrap();
    let cfg_state = disagree_batch.into_parts().1.remove(0);
    assert!(cfg_state.token().idle_writable());
    let cfg_state_req = request(&cfg_state);
    runtime
        .resolve_egress(cfg_state.into_token(), EgressResolution::Written)
        .unwrap();
    let cfg_models_batch = runtime
        .ingest(
            &response(
                &cfg_state_req,
                json!({
                    "model":{"provider":"anthropic","id":"claude-sonnet-4","name":"Sonnet","reasoning":true},
                    "thinkingLevel":"high",
                    "isStreaming":false,
                    "autoCompactionEnabled":true
                }),
            ),
            &Mapper,
        )
        .unwrap();
    let cfg_models = cfg_models_batch.into_parts().1.remove(0);
    assert!(cfg_models.token().idle_writable());
    let cfg_models_req = request(&cfg_models);
    runtime
        .resolve_egress(cfg_models.into_token(), EgressResolution::Written)
        .unwrap();
    let refreshed = runtime
        .ingest(
            &response(
                &cfg_models_req,
                json!({"models":[
                    {"provider":"openai","id":"gpt","name":"GPT","reasoning":true,"contextWindow":200000},
                    {"provider":"anthropic","id":"claude-sonnet-4","name":"Sonnet","reasoning":true,"contextWindow":200000}
                ]}),
            ),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        refreshed.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    assert_eq!(refreshed.egress().len(), 1);
    let final_lv = refreshed.into_parts().1.remove(0);
    assert!(final_lv.token().idle_writable());
    let final_lv_req = request(&final_lv);
    runtime
        .resolve_egress(final_lv.into_token(), EgressResolution::Written)
        .unwrap();
    // 4. Malformed thinking-levels reply settles cleanly with IgnoredDuplicate (no Unsupported, no loop).
    let malformed = runtime
        .ingest(
            &response(&final_lv_req, json!({"levels":["not-a-valid-level"]})),
            &Mapper,
        )
        .expect("malformed levels settles");
    assert!(matches!(
        malformed.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    assert!(runtime.model_config_hydration().unwrap().is_none());
    assert!(!runtime.config_hydrating());
    assert!(
        runtime
            .session_config()
            .unwrap()
            .unreported
            .as_slice()
            .is_empty()
    );
}
