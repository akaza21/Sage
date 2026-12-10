use serde_json::{Value, json};

mod artifact_stream;
mod bridge;
mod bridge_ready;
mod chrome_state;
mod compact_command;
mod config_delivery;
mod extension_lifecycle;
mod extension_messages;
mod followups;
mod fork;
mod harness;
mod native_rpc;
mod oversize_end;
mod pr6_resilience;
mod prompt_images;
mod question_queue;
mod questions;
mod regressions;
mod retry_and_settings;
mod session_facts;
mod sessions;
mod slash_commands;
mod steer;
mod store_ingress;

use super::*;
use crate::{PI_VERSION, test_support::*};
use harness::*;
use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, HarnessAdapter, Prompt,
    test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId, SageServerRequestId},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, SafeResourceRef, ToolCategory},
    lifecycle::ItemLifecycle,
    permissions::PermissionDecision,
};

const PNG_PIXEL: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/xioAAAAASUVORK5CYII=";

#[test]
fn advertised_pi_read_only_policy_emits_only_admitted_prompt() {
    let capabilities =
        sage_acp_core::admitted_modes("pi-rpc", true, Err(sage_acp_core::Unavailable::Missing));
    assert_eq!(capabilities.len(), 1);
    assert_eq!(capabilities[0].id, SessionAccessMode::ReadOnly);
    let mut runtime = fixture_runtime(31);
    ready(&mut runtime);
    let egress = runtime
        .command(prompt_command("inspect", "admitted-pi", capabilities[0].id))
        .unwrap();
    assert_eq!(request(&egress)["type"], "prompt");
}

#[test]
fn pi_thinking_delta_projects_thought_summary_not_assistant_text() {
    let mut runtime = active(31);
    feed(
        &mut runtime,
        json!({"type":"message_start"}),
        "message start",
    );
    let delta = json!({"type":"thinking_delta","contentIndex":0,"delta":"Check the fixture"});
    let batch = feed(&mut runtime, assistant(delta), "thinking delta");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ThoughtSummary { summary }, ItemLifecycle::Streaming)
            if summary.as_str() == "Check the "));
    let end = json!({"type":"thinking_end","contentIndex":0,"content":"Check the fixture"});
    let completed = feed(&mut runtime, assistant(end), "thinking end");
    assert!(matches!(sole_item(&completed),
        (NormalizedPayload::ThoughtSummary { summary }, ItemLifecycle::Completed)
            if summary.as_str() == "Check the fixture"));
}

#[test]
fn pi_read_tool_projects_category_and_project_location() {
    let mut runtime = active(32);
    let batch = feed(&mut runtime, read_start("read-file", true), "read tool");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ToolCall { category: ToolCategory::Read, locations, .. }, _)
            if matches!(locations.as_slice(), [SafeResourceLocation::Resource { resource }]
                if resource.relative_path.as_str() == "src/lib.rs")));
}

#[test]
fn pi_read_tool_projects_bounded_result_without_losing_identity() {
    let mut runtime = active(33);
    feed(&mut runtime, read_start("read-result", true), "read start");
    let update = tool_update("read-result", text_content("first line"));
    let batch = feed(&mut runtime, update, "read update");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ToolCall { category: ToolCategory::Read, output_summary: Some(summary), .. }, _)
            if summary.as_str() == "first line"));
    let empty = tool_update("read-result", json!([]));
    let batch = feed(&mut runtime, empty, "empty replacement snapshot");
    assert!(matches!(
        sole_item(&batch),
        (
            NormalizedPayload::ToolCall {
                output_summary: None,
                ..
            },
            _
        )
    ));
    let end = tool_end("read-result", text_content("final line"));
    let batch = feed(&mut runtime, end, "read end");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ToolCall { category: ToolCategory::Read, output_summary: Some(summary), .. }, _)
            if summary.as_str() == "final line"));
}

#[test]
fn pi_read_images_use_shared_admission_and_reject_invalid_payloads_without_bytes() {
    let max = sage_acp_protocol::intent::IMAGE_BASE64_MAX;
    for (epoch, media, data, admitted) in [
        (34, "image/png", PNG_PIXEL.to_owned(), true),
        (35, "image/png", "not-base64".to_owned(), false),
        (36, "image/svg+xml", "PHN2Zy8+".to_owned(), false),
        (37, "image/png", String::new(), false),
        (38, "image/png", "A".repeat(262_144), false),
        (39, "image/png", "A".repeat(max + 4), false),
    ] {
        let mut runtime = active(epoch);
        feed(&mut runtime, read_start("read-image", true), "read start");
        let image = json!([{"type":"image","mimeType":media,"data":data}]);
        let end = tool_end("read-image", image);
        let batch = feed(&mut runtime, end, "image admission remains nonfatal");
        assert_eq!(
            any_event(&batch, |event| matches!(
                event,
                AdapterEvent::Item {
                    lifecycle: ItemLifecycle::Completed,
                    payload: NormalizedPayload::Image { .. },
                    ..
                }
            )),
            admitted
        );
        if admitted {
            assert!(any_event(&batch, |event| matches!(event,
                AdapterEvent::Item { payload: NormalizedPayload::Image { media_type, data: bytes, source }, .. }
                    if media_type.as_str() == media && bytes.as_str() == data
                    && *source == sage_acp_protocol::intent::ImageSource::Agent)));
        } else {
            assert!(any_event(&batch, |event| matches!(
                event,
                AdapterEvent::Item {
                    payload: NormalizedPayload::Unsupported { .. },
                    ..
                } | AdapterEvent::Unsupported(_)
            )));
            let projected = serde_json::to_string(batch.events()).expect("events json");
            if !data.is_empty() {
                assert!(!projected.contains(&data));
            }
        }
    }
}

#[test]
fn pi_tool_snapshot_cache_evicts_cleanly_on_aggregate_overflow() {
    let mut runtime = active(46);
    for index in 0..129 {
        let id = format!("read-{index}");
        feed(&mut runtime, read_start(&id, false), "read start");
        let update = tool_update(&id, text_content(&"x".repeat(65_536)));
        feed(
            &mut runtime,
            update,
            "tool snapshot cache evicts without poisoning session",
        );
    }
    assert!(!runtime.poisoned);
    assert!(runtime.active_turn.as_ref().is_some_and(|turn| {
        turn.tool_snapshot_bytes <= sage_core::limits::LIMITS.wire.item_bytes_per_turn as usize
    }));
    assert!(runtime.command(AdapterCommand::Cancel).is_ok());
}

#[test]
fn retry_progress_preserves_reported_attempt_counts_even_without_error_text() {
    let mut runtime = active(73);
    let retry = json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3});
    let batch = feed(&mut runtime, retry, "retry");
    assert!(matches!(batch.events(), [AdapterEvent::Item {
        payload: NormalizedPayload::Error { code, message, .. }, ..
    }, AdapterEvent::Session {
        event: sage_acp_protocol::intent::session_event::SessionScopedEvent::Activity(waiting), ..
    }] if code.as_str() == "Attempt failed (attempt 1/3)" && message.as_str().is_empty()
        && waiting.progress.as_ref().map(|text| text.as_str())
            == Some("Attempt 1 of 3 failed; retrying")));
}

#[test]
fn pi_retry_notices_are_sanitized_deduplicated_and_bounded_to_32_per_turn() {
    let mut runtime = active(73);
    for attempt in 1..=32 {
        let retry = json!({"type":"auto_retry_start","attempt":attempt,
            "errorMessage":"Unavailable sk-private Bearer private /secret token=private"});
        let batch = feed(&mut runtime, retry.clone(), "retry");
        assert!(matches!(batch.events(), [AdapterEvent::Item {
            lifecycle: ItemLifecycle::Failed,
            payload: NormalizedPayload::Error { kind: Some(sage_acp_protocol::intent::ErrorKind::Attempt), message, .. }, ..
        }, AdapterEvent::Session { .. }] if message.as_str() == "Unavailable [redacted] Bearer [redacted] [path] [redacted]"));
        let replay = feed(&mut runtime, retry, "replay");
        assert!(matches!(replay.events(), [AdapterEvent::IgnoredDuplicate]));
    }
    let extra = json!({"type":"auto_retry_start","attempt":33,"errorMessage":"Unavailable"});
    let extra = feed(
        &mut runtime,
        extra,
        "extra retry notice past 32 is absorbed cleanly",
    );
    assert!(matches!(extra.events(), [AdapterEvent::Absorbed]));
}

#[test]
fn pi_mixed_read_images_keep_valid_bytes_when_another_image_is_oversized() {
    let mut runtime = active(74);
    feed(
        &mut runtime,
        read_start("mixed-images", false),
        "read start",
    );
    let oversized = "A".repeat(sage_acp_protocol::intent::IMAGE_BASE64_MAX + 4);
    let end = tool_end(
        "mixed-images",
        json!([
            {"type":"image","mimeType":"image/png","data":PNG_PIXEL},
            {"type":"image","mimeType":"image/png","data":oversized}
        ]),
    );
    let batch = feed(&mut runtime, end, "read end");
    let images = count_events(&batch, |event| {
        matches!(
            event,
            AdapterEvent::Item {
                payload: NormalizedPayload::Image { .. },
                ..
            }
        )
    });
    assert_eq!(images, 1);
    assert!(any_event(&batch, |event| matches!(
        event,
        AdapterEvent::Unsupported(_)
    )));
}

#[test]
fn pi_unproven_stream_shapes_and_features_remain_unsupported() {
    let mut runtime = active(47);
    feed(
        &mut runtime,
        json!({"type":"message_start"}),
        "message start",
    );
    for event in [
        json!({"type":"message_update","delta":"untyped arguments"}),
        json!({"type":"plan","entries":[{"content":"not a Pi plan event","status":"pending"}]}),
        json!({"type":"subagent_start","id":"unproven-child"}),
    ] {
        let batch = feed(&mut runtime, event, "unsupported event");
        assert!(matches!(batch.events(), [AdapterEvent::Unsupported(_)]));
        assert!(batch.egress().is_empty());
    }
}

#[test]
fn pi_toolcall_stream_arguments_are_absorbed_without_items() {
    let mut runtime = active(47);
    let delta = assistant(json!({"type":"toolcall_delta","delta":"arguments"}));
    let batch = feed(&mut runtime, delta, "toolcall delta");
    assert!(matches!(batch.events(), [AdapterEvent::Absorbed]));
    assert!(batch.egress().is_empty());
}

#[test]
fn pi_tool_snapshot_budget_is_reused_after_replacement_and_completion() {
    let mut runtime = active(49);
    for index in 0..129 {
        let id = format!("read-{index}");
        let start = read_start(&id, false);
        feed(
            &mut runtime,
            start,
            "terminal snapshots leave room for the next read",
        );
        for text in [
            "x".repeat(65_536),
            "y".repeat(65_536),
            "small".into(),
            "z".repeat(65_536),
        ] {
            let update = tool_update(&id, text_content(&text));
            let context = "snapshots replace rather than accumulate byte reservations";
            feed(&mut runtime, update, context);
        }
        let end = tool_end(&id, text_content(&"final".repeat(13_107)));
        let batch = feed(
            &mut runtime,
            end,
            "tool completion releases its retained snapshot",
        );
        assert!(matches!(sole_item(&batch), (_, ItemLifecycle::Completed)));
    }
}

#[test]
fn pi_available_models_project_session_config() {
    let mut runtime = fixture_runtime(36);
    initialize(&mut runtime);
    let wire = config_wire(&runtime);
    assert_eq!(wire["configOptions"][0]["id"], "pi.model");
    assert_eq!(wire["configOptions"][0]["category"], "model");
    assert_eq!(wire["configOptions"][0]["currentValue"], "openai:gpt");
    assert_eq!(
        wire["configOptions"][0]["options"][0]["value"],
        "openai:gpt"
    );
}

#[test]
fn pi_model_selection_uses_set_model_and_updates_config_after_reply() {
    let mut runtime = fixture_runtime(37);
    ready(&mut runtime);
    let models = runtime
        .command(AdapterCommand::ModelPage { cursor: None })
        .expect("models page");
    let models = deliver(&mut runtime, models);
    let page = json!({"models":[
        {"provider":"openai","id":"gpt","name":"GPT"},
        {"provider":"anthropic","id":"claude","name":"Claude"}
    ]});
    respond(&mut runtime, &models, page, "models reply");
    let egress = runtime
        .configure(&select_intent(37, "pi.model", "anthropic:claude"))
        .expect("model selection")
        .expect("Pi model selection requires a wire command");
    let model_request = deliver(&mut runtime, egress);
    assert_eq!(model_request["type"], "set_model");
    assert_eq!(model_request["provider"], "anthropic");
    assert_eq!(model_request["modelId"], "claude");
    let claude = json!({"provider":"anthropic","id":"claude","name":"Claude"});
    let batch = respond(&mut runtime, &model_request, claude, "model selected");
    let wire = config_wire(&runtime);
    assert_eq!(wire["configOptions"][0]["currentValue"], "anthropic:claude");
    assert!(wire["configOptions"][1].is_null());
    assert!(matches!(batch.events(), [AdapterEvent::IgnoredDuplicate]));
    assert!(batch.egress().is_empty());
    let prompt = prompt_command("Inspect", "model-refresh", SessionAccessMode::ReadOnly);
    let prompt = runtime.command(prompt).unwrap();
    let prompt = deliver(&mut runtime, prompt);
    let batch = respond(&mut runtime, &prompt, Value::Null, "prompt reply");
    let state = deliver_only(&mut runtime, &batch);
    assert_eq!(state["type"], "get_state");
    let refreshed = json!({"model":{"provider":"anthropic","id":"claude"},"thinkingLevel":"off"});
    let batch = respond(&mut runtime, &state, refreshed, "refreshed state");
    let levels = deliver_only(&mut runtime, &batch);
    respond(
        &mut runtime,
        &levels,
        json!({"levels":["off"]}),
        "new model levels",
    );
    assert_eq!(
        config_wire(&runtime)["configOptions"][1]["currentValue"],
        "off"
    );
}

#[test]
fn pi_thinking_config_uses_reported_levels_only() {
    let mut runtime = fixture_runtime(38);
    ready(&mut runtime);
    let wire = config_wire(&runtime);
    assert_eq!(wire["configOptions"][1]["id"], "pi.thinking");
    assert_eq!(wire["configOptions"][1]["category"], "effort");
    assert!(wire["configOptions"][1].get("defaultValue").is_none());
    assert_eq!(wire["configOptions"][1]["currentValue"], "high");
    assert_eq!(wire["configOptions"][1]["options"][0]["value"], "off");
    assert_eq!(wire["configOptions"][1]["options"][1]["value"], "high");
    assert!(wire["configOptions"][1]["options"][2].is_null());
}

#[test]
fn pi_thinking_selection_is_correlated_and_model_bounded() {
    let mut runtime = fixture_runtime(39);
    ready(&mut runtime);
    let intent = |level: &str| select_intent(39, "pi.thinking", level);
    assert!(matches!(
        runtime.configure(&intent("max")),
        Err(AdapterRuntimeError::Operation)
    ));
    let egress = runtime
        .configure(&intent("off"))
        .expect("thinking selection")
        .expect("Pi thinking selection requires a wire command");
    let request = deliver(&mut runtime, egress);
    assert_eq!(request["type"], "set_thinking_level");
    assert_eq!(request["level"], "off");
    assert!(runtime.config_pending());
    assert_eq!(
        config_wire(&runtime)["configOptions"][1]["currentValue"],
        "high"
    );
    respond(&mut runtime, &request, Value::Null, "thinking selected");
    assert!(!runtime.config_pending());
    assert_eq!(
        config_wire(&runtime)["configOptions"][1]["currentValue"],
        "off"
    );
}

#[test]
fn pi_poisoned_idle_runtime_rejects_config_and_thinking_discovery() {
    let mut runtime = fixture_runtime(48);
    ready(&mut runtime);
    let models = runtime
        .command(AdapterCommand::ModelPage { cursor: None })
        .expect("models request");
    runtime
        .resolve_egress(models.into_token(), EgressResolution::DeliveryUnknown)
        .expect("unknown delivery poisons runtime");
    assert!(matches!(
        runtime.configure(&select_intent(48, "pi.model", "openai:gpt")),
        Err(AdapterRuntimeError::Operation)
    ));
    assert!(matches!(
        runtime.begin_thinking_discovery(),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn pi_late_levels_add_thinking_option_after_session_ready() {
    let mut runtime = fixture_runtime(40);
    let levels = ready_until_levels(&mut runtime);
    let before = config_wire(&runtime);
    assert_eq!(before["configOptions"][0]["id"], "pi.model");
    assert!(before["configOptions"][1].is_null());
    assert_eq!(runtime.capabilities().unwrap().config_count, 1);
    respond(
        &mut runtime,
        &levels,
        json!({"levels":["off","high"]}),
        "levels reply",
    );
    assert_eq!(
        config_wire(&runtime)["configOptions"][1]["id"],
        "pi.thinking"
    );
    assert_eq!(runtime.capabilities().unwrap().config_count, 2);
}

#[test]
fn pi_empty_thinking_levels_keep_model_only_config() {
    let mut runtime = fixture_runtime(41);
    let levels = ready_until_levels(&mut runtime);
    respond(&mut runtime, &levels, json!({"levels":[]}), "empty levels");
    assert!(config_wire(&runtime)["configOptions"][1].is_null());
    assert_eq!(runtime.capabilities().unwrap().config_count, 1);
}

#[test]
fn pi_malformed_or_failed_idle_levels_keep_model_only_without_egress() {
    let duplicate = |event: &AdapterEvent| matches!(event, AdapterEvent::IgnoredDuplicate);
    let mut malformed = fixture_runtime(42);
    let levels = ready_until_levels(&mut malformed);
    let bad = json!({"levels":"bad"});
    let batch = respond(&mut malformed, &levels, bad, "malformed levels diagnostic");
    assert!(any_event(&batch, duplicate));
    assert!(config_wire(&malformed)["configOptions"][1].is_null());

    let mut failed = fixture_runtime(43);
    ready_until_levels(&mut failed);
    let failure = json!({"type":"response","command":"get_available_thinking_levels","success":false,"error":"Unknown command: get_available_thinking_levels"});
    let batch = feed(&mut failed, failure, "failed levels diagnostic");
    assert!(any_event(&batch, duplicate));
    assert!(config_wire(&failed)["configOptions"][1].is_null());
}

#[test]
fn pi_levels_for_ended_session_or_other_owner_are_dropped() {
    let mut runtime = fixture_runtime(44);
    let levels = ready_until_levels(&mut runtime);
    runtime.external_session = Some(ExternalId::new("session", "replacement").unwrap());
    let batch = respond(
        &mut runtime,
        &levels,
        json!({"levels":["off","high"]}),
        "late levels",
    );
    assert!(matches!(batch.events(), [AdapterEvent::IgnoredLate]));
    assert!(config_wire(&runtime)["configOptions"][1].is_null());

    let mut other = fixture_runtime(45);
    let levels = ready_until_levels(&mut other);
    other.session_id = SageAgentSessionId::parse("other-owner").unwrap();
    let data = json!({"levels":["off","high"]});
    let batch = respond(&mut other, &levels, data, "foreign owner levels");
    assert!(matches!(batch.events(), [AdapterEvent::IgnoredLate]));
    assert!(config_wire(&other)["configOptions"][1].is_null());
}

#[test]
fn initialize_is_strictly_staged_and_delivery_outcomes_do_not_replay() {
    let initialized = |epoch: u64| {
        let mut runtime = fixture_runtime(epoch);
        let first = runtime.command(AdapterCommand::Initialize).expect("first");
        (runtime, first.into_token())
    };
    let (mut ordered, token) = initialized(1);
    assert_eq!(
        ordered.resolve_egress(token.clone(), EgressResolution::Written),
        Err(AdapterRuntimeError::EgressIntent)
    );
    ordered
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queued");
    ordered
        .resolve_egress(token, EgressResolution::Written)
        .expect("written after queue");

    let (mut rejected, token) = initialized(2);
    rejected
        .resolve_egress(token, EgressResolution::QueueRejected)
        .expect("queue rollback");
    assert!(rejected.command(AdapterCommand::Initialize).is_ok());

    let (mut zero, token) = initialized(3);
    zero.resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queued");
    zero.resolve_egress(token, EgressResolution::WriteZeroBytes)
        .expect("zero-byte rollback");
    assert!(zero.command(AdapterCommand::Initialize).is_ok());

    let (mut unknown, token) = initialized(4);
    unknown
        .resolve_egress(token, EgressResolution::DeliveryUnknown)
        .expect("unknown recorded");
    assert!(matches!(
        unknown.command(AdapterCommand::Initialize),
        Err(AdapterRuntimeError::Operation)
    ));

    let (mut malformed, _) = initialized(11);
    assert!(matches!(
        malformed.ingest(&frame(json!("invalid")), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
    assert!(matches!(
        malformed.command(AdapterCommand::Initialize),
        Err(AdapterRuntimeError::Operation)
    ));

    let (mut forged, _) = initialized(5);
    let forged_reply = json!({"type":"response","id":"pi-5-2","command":"get_available_models",
        "success":true,"data":{"models":[]}});
    assert!(matches!(
        forged.ingest(&frame(forged_reply), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
}

#[test]
fn lifecycle_models_text_tools_usage_cancel_and_unavailable_commands_are_normalized() {
    let mut runtime = fixture_runtime(6);
    initialize(&mut runtime);
    let capabilities = runtime.capabilities().expect("capabilities");
    assert!(capabilities.new_session && capabilities.prompt && capabilities.cancel);
    assert!(capabilities.resume_session);
    assert!(!capabilities.load_session && !capabilities.close_session);
    let pi_session = || ExternalId::new("id", "pi-session").expect("id");
    for command in [
        AdapterCommand::ResumeSession {
            external_session_id: pi_session(),
            native_root: r"C:\repo".into(),
            model: None,
        },
        AdapterCommand::LoadSession {
            external_session_id: pi_session(),
        },
        AdapterCommand::CloseSession,
        AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: Some(RequiredText::new("model", "other:model").expect("model")),
        },
    ] {
        assert!(matches!(
            runtime.command(command),
            Err(AdapterRuntimeError::UnsupportedCommand)
        ));
    }
    let session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\private\must-not-enter-wire".into(),
            model: Some(RequiredText::new("model", "openai:gpt").expect("model")),
        })
        .expect("new session");
    assert!(!String::from_utf8_lossy(session.frame().payload()).contains("private"));
    let value = deliver(&mut runtime, session);
    respond(&mut runtime, &value, opened(), "session");
    running(&mut runtime);

    let start = feed(&mut runtime, json!({"type":"message_start"}), "text start");
    assert!(matches!(start.events(), [AdapterEvent::Absorbed]));
    let first = feed(&mut runtime, text_delta("hello "), "delta");
    let [
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::Text { .. },
            ..
        },
    ] = first.events()
    else {
        panic!("text item")
    };
    assert_eq!(
        id.turn_client_message_id.as_ref().expect("client").as_str(),
        "client-pi-1"
    );
    let second = feed(&mut runtime, text_delta("world"), "second delta");
    assert!(
        matches!(sole_item(&second), (NormalizedPayload::Text { text }, _) if text.as_str() == "hello "),
        "a word still arriving is held back"
    );
    let completed = feed(&mut runtime, json!({"type":"message_end"}), "text end");
    assert!(matches!(sole_item(&completed),
        (NormalizedPayload::Text { text }, _) if text.as_str() == "hello world"));
    let tool = feed(&mut runtime, read_start("read-1", false), "tool");
    assert!(matches!(
        sole_item(&tool),
        (NormalizedPayload::ToolCall { .. }, _)
    ));
    let finished = json!({"type":"tool_execution_end","toolCallId":"read-1","isError":false});
    feed(&mut runtime, finished, "tool end");
    let cancel = runtime.command(AdapterCommand::Cancel).expect("cancel");
    assert!(cancel.token().is_control() && cancel.token().is_cancel());
    assert_eq!(request(&cancel)["type"], "abort");
    deliver(&mut runtime, cancel);
    let agent_end = json!({"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"aborted","usage":{"input":2,"output":1}}],"willRetry":false});
    let ended = feed(&mut runtime, agent_end, "agent end");
    assert!(matches!(ended.events(), [AdapterEvent::Usage { .. }]));
    let terminal = feed(&mut runtime, json!({"type":"agent_settled"}), "settled");
    assert!(matches!(
        terminal.events(),
        [AdapterEvent::Turn {
            state: sage_acp_protocol::lifecycle::TurnState::Cancelled,
            ..
        }]
    ));
}

#[test]
fn a_pi_choice_answer_does_not_emit_denial_and_records_resolved_allowed() {
    let mut runtime = active(7);
    let ask = json!({"type":"extension_ui_request","id":"write-1","method":"select",
        "title":"Allow tool?","options":["Allow","Block"]});
    let batch = feed(&mut runtime, ask, "permission");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest {
                category: ToolCategory::Other,
                ..
            },
            ..
        }]
    ));
    assert!(batch.egress().is_empty());
    let AdapterEvent::PermissionRequest {
        external_request_id,
        ..
    } = &batch.events()[0]
    else {
        panic!("permission request")
    };
    assert_eq!(external_request_id.as_str(), "write-1");
    let answer = json!([{"questionId":"answer","selectedOption":"Allow"}]);
    let decision = PermissionDecision::Answer(serde_json::from_value(answer).unwrap());
    let allow = runtime
        .command(resolve_permission("write-1", decision))
        .expect("allow once");
    assert!(!allow.token().is_mandatory());
    assert_eq!(allow.token().allow_request(), Some("write-1"));
    let body = request(&allow);
    assert_eq!(body["type"], "extension_ui_response");
    assert_eq!(body["id"], "write-1");
    assert_eq!(body["value"], "Allow");
    runtime
        .resolve_egress(allow.token().clone(), EgressResolution::Queued)
        .expect("queued");
    runtime
        .resolve_egress(allow.into_token(), EgressResolution::Written)
        .expect("written");
}

#[test]
fn allow_once_on_pi_rejects_an_ambiguous_select_option() {
    let mut runtime = active(13);
    let ask = json!({"type":"extension_ui_request","id":"disallow-1","method":"select",
        "title":"Allow tool?","options":["Disallow","Block"]});
    feed(&mut runtime, ask, "permission");
    assert!(matches!(
        runtime.command(resolve_permission(
            "disallow-1",
            PermissionDecision::AllowOnce
        )),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
}

#[test]
fn durable_permission_id_correlates_to_pi_request_id() {
    let mut runtime = active(12);
    let ask = json!({"type":"extension_ui_request","id":"pi-correlation","method":"confirm",
        "title":"Allow tool?","message":"Allow write?"});
    let batch = feed(&mut runtime, ask, "permission");
    let AdapterEvent::PermissionRequest {
        external_request_id,
        ..
    } = &batch.events()[0]
    else {
        panic!("permission request")
    };
    assert_eq!(external_request_id.as_str(), "pi-correlation");
}

#[test]
fn later_decision_uses_the_shared_helper_not_permission_intent_reject() {
    let mut runtime = fixture_runtime(11);
    assert!(matches!(
        runtime.command(resolve_permission(
            "request-pi-missing",
            PermissionDecision::DENY
        )),
        Err(AdapterRuntimeError::LaterPermissionMiss)
    ));
}

#[test]
fn malformed_unknown_and_capacity_plus_one_are_bounded() {
    let mut runtime = fixture_runtime(9);
    assert!(matches!(
        runtime.ingest(&frame(json!("invalid")), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
    ready(&mut runtime);
    running(&mut runtime);
    let unknown = feed(&mut runtime, json!({"type":"future_event"}), "unknown");
    assert!(matches!(unknown.events(), [AdapterEvent::Unsupported(_)]));

    let mut full = fixture_runtime(10);
    initialize(&mut full);
    for _ in 0..16 {
        full.command(AdapterCommand::ModelPage { cursor: None })
            .expect("bounded request");
    }
    assert!(matches!(
        full.command(AdapterCommand::ModelPage { cursor: None }),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn text_snapshot_plus_one_poison_and_prompt_rollback_clear_state() {
    let mut rollback = fixture_runtime(12);
    ready(&mut rollback);
    let prompt = prompt_command("rollback", "rollback-client", SessionAccessMode::ReadOnly);
    let prompt = rollback.command(prompt).expect("prompt");
    rollback
        .resolve_egress(prompt.into_token(), EgressResolution::QueueRejected)
        .expect("rollback");
    assert!(rollback.active_turn.is_none());

    let mut bounded = active(13);
    feed(&mut bounded, json!({"type":"message_start"}), "start");
    feed(
        &mut bounded,
        text_delta(&"x".repeat(262_144)),
        "exact bound",
    );
    let context = "over-cap text delta clips cleanly without poisoning";
    feed(&mut bounded, text_delta("x"), context);
    assert!(!bounded.poisoned);
    assert!(
        bounded
            .active_turn
            .as_ref()
            .and_then(|turn| turn.text_snapshot.as_ref())
            .is_some_and(|snapshot| snapshot.len() == 262_144)
    );
    assert!(bounded.command(AdapterCommand::Cancel).is_ok());
}

#[test]
fn split_chunk_secrets_and_paths_are_redacted_after_snapshot_join() {
    let mut runtime = active(14);
    feed(&mut runtime, json!({"type":"message_start"}), "start");
    let mut rendered = String::new();
    for delta in [
        "Bearer ",
        "token-secret ",
        "C:",
        r"\Users\private ",
        "sk-",
        "private",
    ] {
        let batch = feed(&mut runtime, text_delta(delta), "chunk");
        rendered = format!("{:?}", batch.events());
    }
    assert!(rendered.contains("Bearer"));
    assert!(!rendered.contains("token-secret"));
    assert!(rendered.contains(r"C:\\Users\\private "));
    assert!(!rendered.contains("sk-"));
}

#[test]
fn dense_pi_tool_execution_recovers_while_dense_ui_request_fails_closed() {
    use sage_acp_core::StructuralError;

    let mut runtime = active(41);
    feed(&mut runtime, read_start("pi-tool-1", true), "tool start");
    let lines: Vec<_> = (0..700)
        .map(|i| json!({"type": "text", "text": format!("line {i}")}))
        .collect();
    let dense_end = frame(
        json!({"type": "tool_execution_end", "toolCallId": "pi-tool-1",
        "toolName": "read", "isError": false, "result": { "content": lines }}),
    );
    assert_eq!(
        runtime.validate_ingress(&dense_end),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_end, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense Pi tool_execution_end recovers cleanly");
    assert!(
        any_event(&recovered, |event| matches!(
            event,
            AdapterEvent::Item { .. }
        )),
        "tool end should still project: {:?}",
        recovered.events()
    );

    let dense_ui = frame(
        json!({"type": "extension_ui_request", "id": "ui-1", "method": "select", "options": vec!["a"; 700]}),
    );
    let cancelled = runtime
        .recover_structural_frame(&dense_ui, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense extension_ui_request auto-cancels instead of tearing down");
    assert_eq!(cancelled.events(), &[AdapterEvent::IgnoredLate]);
    assert_eq!(cancelled.egress().len(), 1);
    assert!(cancelled.egress()[0].token().is_reply());
    let cancel_wire: Value =
        serde_json::from_slice(cancelled.egress()[0].frame().payload()).unwrap();
    assert_eq!(cancel_wire["type"], "extension_ui_response");
    assert_eq!(cancel_wire["id"], "ui-1");
    assert_eq!(cancel_wire["cancelled"], true);
}

#[test]
fn pi_absorbs_bash_execution_update_and_sums_all_assistant_messages_in_agent_end() {
    let mut runtime = active(42);
    let update = json!({"type": "bash_execution_update", "output": "running..."});
    let bash_update = feed(&mut runtime, update, "bash_execution_update absorbed");
    assert!(
        !any_event(&bash_update, |ev| matches!(
            ev,
            AdapterEvent::Item {
                payload: NormalizedPayload::Unsupported { .. },
                ..
            }
        )),
        "bash_execution_update must not emit Unsupported rows: {:?}",
        bash_update.events()
    );

    let message = |stop: &str, input: u64, output: u64, read: u64, write: u64, cost: f64| {
        json!({"role": "assistant", "model": "claude-sonnet-4-5", "provider": "anthropic",
            "stopReason": stop, "usage": {"input": input, "output": output, "cacheRead": read,
            "cacheWrite": write, "cost": { "total": cost }}})
    };
    let messages = [
        message("toolUse", 100, 40, 500, 50, 0.02),
        message("stop", 200, 60, 700, 25, 0.03),
    ];
    let end = json!({"type": "agent_end", "messages": messages});
    let ended = feed(&mut runtime, end, "agent_end");
    let spend = ended
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::TurnSpend {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micros,
                ..
            } => Some((
                *input_tokens,
                *output_tokens,
                *cache_read_tokens,
                *cache_write_tokens,
                *cost_micros,
            )),
            _ => None,
        })
        .expect("TurnSpend emitted");
    assert_eq!(spend, (300, 100, 1_200, 75, Some(50_000)));
}
