use serde_json::{Value, json};

use super::fixture::*;
use super::*;
#[path = "runtime_cancel_tests.rs"]
mod cancel;
#[path = "runtime_elicitation_tests.rs"]
mod elicitation;
#[path = "parity_tests.rs"]
mod parity;
#[path = "runtime_plan_tests.rs"]
mod plan;
#[path = "runtime_refresh_tests.rs"]
mod refresh;
use sage_acp_core::{
    prompt::Prompt,
    runtime::NativeRuntime,
    test_support::{prompt_command, prompt_command_with},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, SageChatId, SageProjectId},
    intent::NormalizedPayload,
    lifecycle::TurnState,
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};

fn ask(text: &str) -> AdapterCommand {
    prompt_command(text, "client-1", SessionAccessMode::Ask)
}

fn steer_command(text: &str, client: &str) -> AdapterCommand {
    AdapterCommand::Steer {
        prompt: Prompt::new("prompt", text).unwrap(),
        client_message_id: RequiredText::new("client", client).unwrap(),
    }
}

fn body(egress: &AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).unwrap()
}

fn deliver(runtime: &mut ClaudeSdkRuntime, egress: AdapterEgress) -> Value {
    let sdk = body(&egress);
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .unwrap();
    sdk
}

fn ingest(runtime: &mut ClaudeSdkRuntime, sdk: Value) -> (Vec<AdapterEvent>, Vec<AdapterEgress>) {
    runtime.ingest(&frame(sdk), &Mapper).unwrap().into_parts()
}

fn initialize_with(runtime: &mut ClaudeSdkRuntime, response: Value) -> Vec<AdapterEvent> {
    let initialize = send(runtime, AdapterCommand::Initialize);
    reply(runtime, &initialize, response)
}

fn catalog(commands: Value) -> Value {
    json!({"commands":commands,"current_permission_mode":"default",
        "models":[{"value":"default","displayName":"Default"}]})
}

fn new_session(runtime: &mut ClaudeSdkRuntime) -> Value {
    let command = AdapterCommand::NewSession {
        native_root: "/w".into(),
        model: None,
    };
    send(runtime, command)
}

fn open_session(runtime: &mut ClaudeSdkRuntime) {
    let session = new_session(runtime);
    reply(runtime, &session, json!({"applied":{}}));
}

fn owner(project: &str, chat: &str) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse(project).unwrap(),
        chat_id: SageChatId::parse(chat).unwrap(),
        session_id: SageAgentSessionId::parse("session-claude-sdk").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

fn tool_use(message: &str, id: &str, name: &str, input: Value) -> Value {
    json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":message,"content":[
        {"type":"tool_use","id":id,"name":name,"input":input}]}})
}

fn can_use_tool(request_id: &str, tool: &str, tool_use_id: &str, input: Value) -> Value {
    json!({"type":"control_request","request_id":request_id,"request":{
        "subtype":"can_use_tool","tool_name":tool,"tool_use_id":tool_use_id,"input":input}})
}

fn card_of(events: &[AdapterEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        AdapterEvent::PermissionRequest {
            external_request_id,
            ..
        } => Some(external_request_id.as_str().to_owned()),
        _ => None,
    })
}

fn card(events: &[AdapterEvent], expected: &str) -> String {
    card_of(events).expect(expected)
}

fn resolve(
    runtime: &mut ClaudeSdkRuntime,
    request_id: &str,
    decision: PermissionDecision,
) -> AdapterEgress {
    runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(request_id).unwrap(),
            decision,
        })
        .unwrap()
}

fn completed(events: &[AdapterEvent]) -> bool {
    matches!(
        events.last(),
        Some(AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        })
    )
}

fn ended_bare() -> Value {
    json!({"type":"result","subtype":"success","is_error":false})
}

fn turn_started(events: &[AdapterEvent]) -> bool {
    matches!(events, [AdapterEvent::TurnStarted { .. }])
}

fn absorbed(events: &[AdapterEvent]) -> bool {
    matches!(events, [AdapterEvent::Absorbed])
}

#[test]
fn model_changes_refresh_effort_placement_without_command_readvertisement() {
    use sage_acp_protocol::session_config::{ConfigId, ConfigMutation, ConfigValue};
    let mut runtime = runtime();
    initialize_with(
        &mut runtime,
        json!({
            "commands":[{"name":"effort","description":"Adjust effort","builtin":true}],
            "current_permission_mode":"default",
            "models":[
                {"value":"sonnet","displayName":"Sonnet","supportsEffort":true,"supportedEffortLevels":["low","high"]},
                {"value":"haiku","displayName":"Haiku","supportsEffort":false}
            ]
        }),
    );
    open_session(&mut runtime);
    let mut revision = runtime.available_commands().snapshot().revision;
    for (model, control) in [("haiku", None), ("sonnet", Some("effortPicker"))] {
        let egress = runtime
            .configure(&ConfigIntent {
                owner: owner("project-a", "chat-a"),
                expected_config_revision: serde_json::from_value(json!("1")).unwrap(),
                mutation: ConfigMutation::Option {
                    config_id: ConfigId::new("id", "model").unwrap(),
                    value: ConfigValue::Select {
                        value: ConfigId::new("model", model).unwrap(),
                    },
                },
            })
            .unwrap()
            .unwrap();
        let request = deliver(&mut runtime, egress);
        let expected = json!({"subtype":"set_model","model":model});
        assert_eq!(request["request"], expected);
        reply(&mut runtime, &request, json!({}));
        let list = runtime.available_commands().snapshot();
        revision += 1;
        assert_eq!(list.revision, revision);
        let effort = list.commands.iter().find(|c| c.name == "effort").unwrap();
        let placement = serde_json::to_value(effort).unwrap()["placement"].clone();
        assert_eq!(placement["section"], "modelAndAccess");
        assert_eq!(placement["control"].as_str(), control);
        assert!(list.validate(revision, "/effort").is_ok());
    }
}

#[test]
fn oversized_claude_sdk_catalog_reaches_shared_admission_through_wire_ingress() {
    let mut runtime = runtime();
    let initialize = send(&mut runtime, AdapterCommand::Initialize);
    let commands: Vec<_> = (0..600)
        .map(|i| json!({"name":format!("cmd{i:03}"),"description":"Command"}))
        .collect();
    let incoming = frame(json!({"type":"control_response","response":{
        "subtype":"success","request_id":initialize["request_id"],
        "response":{"commands":commands,"current_permission_mode":"default"}}}));
    runtime.validate_ingress(&incoming).unwrap();
    let batch = runtime.ingest(&incoming, &Mapper).unwrap();
    assert!(matches!(batch.events(), [AdapterEvent::Initialized { .. }]));
    open_session(&mut runtime);
    let list = runtime.available_commands().snapshot();
    assert_eq!((list.commands.len(), list.omitted), (512, 90));
    assert_eq!(list.commands[0].name, "status");
    assert_eq!(list.commands[1].name, "mcp");
    assert_eq!(list.commands.last().unwrap().name, "cmd509");
    assert!(list.validate(list.revision, "/cmd509").is_ok());
    assert!(list.validate(list.revision, "/cmd510").is_err());

    let changed = frame(json!({"type":"system","subtype":"commands_changed",
        "commands":commands.into_iter().rev().collect::<Vec<_>>() }));
    runtime.validate_ingress(&changed).unwrap();
    runtime.ingest(&changed, &Mapper).unwrap();
    let changed = runtime.available_commands().snapshot();
    assert!(changed.revision > list.revision);
    assert_eq!((changed.commands.len(), changed.omitted), (512, 90));
    assert_eq!(changed.commands[2].name, "cmd599");
    assert_eq!(changed.commands.last().unwrap().name, "cmd090");
    assert!(changed.validate(changed.revision, "/cmd090").is_ok());
    assert!(changed.validate(changed.revision, "/cmd089").is_err());
}

#[test]
fn sdk_catalog_ceiling_keeps_unrelated_arrays_and_uncorrelated_replies_bounded() {
    use sage_acp_core::transport::StructuralError;
    let mut runtime = runtime();
    let initialize = send(&mut runtime, AdapterCommand::Initialize);
    let id = &initialize["request_id"];
    let response = |id: &Value, commands: Value| {
        json!({"type":"control_response","response":{
        "subtype":"success","request_id":id,"response":{"commands":commands,
        "current_permission_mode":"default"}}})
    };
    let oversized = json!(vec![Value::Null; 513]);
    for value in [
        response(&json!("foreign"), oversized.clone()),
        response(id, json!(vec![Value::Null; 2049])),
        response(id, json!([{"name":"cmd","aliases":oversized}])),
        json!({"type":"system","subtype":"init","commands":oversized}),
        json!({"type":"system","subtype":"commands_changed","commands":[{"name":"cmd","aliases":oversized}]}),
        json!({"type":"system","subtype":"commands_changed","commands":[],"other":oversized}),
    ] {
        let incoming = frame(value);
        let invalid = runtime.validate_ingress(&incoming);
        assert_eq!(invalid, Err(StructuralError::ArrayTooLarge));
        assert!(runtime.ingest(&incoming, &Mapper).is_err());
    }
    let commands: Vec<_> = (0..2048)
        .map(|i| json!({"name":format!("cmd{i:04}")}))
        .collect();
    let incoming = frame(response(id, json!(commands)));
    runtime.validate_ingress(&incoming).unwrap();
    let events = runtime.ingest(&incoming, &Mapper).unwrap();
    assert!(matches!(
        events.events(),
        [AdapterEvent::Initialized { .. }]
    ));
    open_session(&mut runtime);
    for count in [2048, 2049] {
        let incoming = frame(json!({"type":"system","subtype":"commands_changed",
            "commands":vec![json!({"name":"cmd"}); count]}));
        assert_eq!(runtime.validate_ingress(&incoming).is_ok(), count == 2048);
        assert_eq!(runtime.ingest(&incoming, &Mapper).is_ok(), count == 2048);
    }
}

#[test]
fn a_large_managed_policy_in_an_unread_reply_never_fails_a_launch() {
    use sage_acp_protocol::session_control::{ConversationTarget, SessionControl};
    let deny: Vec<String> = (0..700)
        .map(|rule| format!("Bash(tool-{rule}:*)"))
        .collect();
    let policy = json!({"permissions":{"deny":deny},
        "env":(0..300).map(|key| (format!("K{key}"), json!("v"))).collect::<serde_json::Map<_, _>>()});
    let settings = |request: &Value| {
        assert_eq!(request["request"]["subtype"], "get_settings");
        frame(
            json!({"type":"control_response","response":{"subtype":"success",
            "request_id":request["request_id"],"response":{"effective":policy,"sources":[{"source":"policySettings","settings":policy}]}}}),
        )
    };
    let taken = |runtime: &mut ClaudeSdkRuntime, incoming: &Frame| {
        runtime.validate_ingress(incoming).unwrap();
        runtime.ingest(incoming, &Mapper).unwrap().into_parts().0
    };
    let mut runtime = runtime();
    initialize_with(&mut runtime, catalog(json!([])));
    let session = new_session(&mut runtime);
    let foreign = settings(&json!({"request_id":"foreign","request":{"subtype":"get_settings"}}));
    assert_eq!(
        runtime.validate_ingress(&foreign),
        Err(sage_acp_core::transport::StructuralError::ArrayTooLarge)
    );
    let events = taken(&mut runtime, &settings(&session));
    let session_ready = matches!(events.first(), Some(AdapterEvent::SessionReady { .. }));
    assert!(session_ready, "{events:?}");
    let target = ConversationTarget {
        turn_id: sage_acp_protocol::contract::SageTurnId::parse(
            "turn-0b7d6c8e-3c1a-4f7e-9a51-2f6d8c1e4b90",
        )
        .unwrap(),
        native_turn_id: None,
        following_messages: 0,
        prompt_digest: None,
    };
    let rewind = SessionControl::RewindConversation {
        before: target.clone(),
    };
    let fork_at = SessionControl::ForkAt { target };
    for start in 0..3 {
        let egress = match start {
            0 => runtime.fork_session(),
            1 => runtime.session_control(&fork_at),
            _ => runtime.session_control(&rewind),
        }
        .unwrap();
        let request = deliver(&mut runtime, egress);
        taken(&mut runtime, &settings(&request));
        assert!(runtime.take_native_rpc_reply().is_some(), "{request}");
    }
}

#[test]
fn a_claude_code_turn_reaches_the_store_as_shared_events() {
    let mut runtime = ready();
    let user = send(&mut runtime, ask("Fix the bug"));
    assert_eq!(user["type"], "user");
    assert_eq!(user["message"]["content"][0]["text"], "Fix the bug");

    let mut events = Vec::new();
    for sdk in [
        json!({"type":"system","subtype":"init","session_id":"x"}),
        json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1"}}}),
        json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Looking"}}}),
        json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Editing lib.rs"}}}),
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
            {"type":"text","text":"Editing lib.rs"},
            {"type":"tool_use","id":"toolu_1","name":"Edit","input":{"file_path":"/w/src/lib.rs","old_string":"a","new_string":"b"}}]}}),
        json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":2}}),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    let payloads: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::Item { payload, .. } => Some(payload),
            _ => None,
        })
        .collect();
    assert!(payloads.iter().any(|p| matches!(p, NormalizedPayload::ThoughtSummary { summary } if summary.as_str() == "Looking")));
    assert!(payloads.iter().any(
        |p| matches!(p, NormalizedPayload::Text { text } if text.as_str() == "Editing lib.rs")
    ));
    let tool = |p: &&NormalizedPayload| matches!(p, NormalizedPayload::ToolCall { .. });
    assert!(payloads.iter().any(tool));
    assert!(events.iter().any(|event| matches!(event, AdapterEvent::FilePair { old_text, new_text, .. } if old_text == "a" && new_text == "b")));
    assert!(completed(&events));
}

#[test]
fn a_tool_approval_round_trips_to_claude_code() {
    let mut runtime = ready();
    send(&mut runtime, ask("Run tests"));
    let input = json!({"command":"cargo test"});
    feed(&mut runtime, tool_use("m", "t1", "Bash", input.clone()));
    let events = feed(&mut runtime, can_use_tool("cli-1", "Bash", "t1", input));
    let request_id = card(&events, "permission request");
    let sdk = body(&resolve(
        &mut runtime,
        &request_id,
        PermissionDecision::AllowOnce,
    ));
    assert_eq!(
        sdk["response"],
        json!({"subtype":"success","request_id":"cli-1","response":{"behavior":"allow","updatedInput":{"command":"cargo test"}}})
    );
}

#[test]
fn always_allowing_an_edit_keeps_the_turn_running_in_accept_edits() {
    let mut runtime = ready();
    send(&mut runtime, ask("Write notes"));
    let input = json!({"file_path":"/w/notes.txt","content":"x\n"});
    feed(&mut runtime, tool_use("m", "w1", "Write", input.clone()));
    let mut request = can_use_tool("cli-w", "Write", "w1", input);
    request["request"]["permission_suggestions"] = json!([
        {"type":"setMode","mode":"acceptEdits","destination":"session"},
        {"type":"setMode","mode":"bypassPermissions","destination":"session"}]);
    let events = feed(&mut runtime, request);
    let request_id = card(&events, "edit card");
    let sdk = body(&resolve(
        &mut runtime,
        &request_id,
        PermissionDecision::ALLOW_ALWAYS,
    ));
    assert_eq!(
        sdk["response"]["response"]["updatedPermissions"],
        json!([{"type":"setMode","mode":"acceptEdits","destination":"session"}])
    );
    let status =
        json!({"type":"system","subtype":"status","status":null,"permissionMode":"acceptEdits"});
    let (events, egress) = ingest(&mut runtime, status);
    assert!(egress.is_empty(), "the turn was cancelled");
    assert!(!format!("{events:?}").contains("Notice"), "{events:?}");
}

fn bash_card(runtime: &mut ClaudeSdkRuntime, suggestions: Value) -> (String, NormalizedPayload) {
    send(runtime, ask("Run tests"));
    let input = json!({"command":"cargo test"});
    feed(runtime, tool_use("m", "t1", "Bash", input.clone()));
    let mut request = can_use_tool("cli-1", "Bash", "t1", input);
    request["request"]["permission_suggestions"] = suggestions;
    feed(runtime, request)
        .into_iter()
        .find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                external_request_id,
                payload,
                ..
            } => Some((external_request_id.as_str().to_owned(), payload)),
            _ => None,
        })
        .expect("bash card")
}

#[test]
fn each_suggested_rule_destination_is_its_own_always_allow_scope() {
    use sage_acp_protocol::contract::SafeText;
    let session = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test"}],
        "behavior":"allow","destination":"session"});
    let local = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}],
        "behavior":"allow","destination":"localSettings"});
    let mut runtime = ready();
    let (request_id, payload) = bash_card(&mut runtime, json!([session, local]));
    let NormalizedPayload::PermissionRequest {
        always_allow_scopes,
        ..
    } = payload
    else {
        panic!("permission payload");
    };
    let scopes: Vec<_> = always_allow_scopes
        .as_slice()
        .iter()
        .map(|scope| (scope.id.as_str(), scope.label.as_str()))
        .collect();
    assert_eq!(
        scopes,
        [
            (
                "allow-always-session",
                "Yes, and don't ask again this session"
            ),
            (
                "allow-always-localSettings",
                "Yes, and don't ask again in this project"
            ),
        ]
    );
    let scope = SafeText::new("scope", "allow-always-localSettings").unwrap();
    let decision = PermissionDecision::AllowAlways(Some(scope));
    let sdk = body(&resolve(&mut runtime, &request_id, decision));
    assert_eq!(
        sdk["response"]["response"],
        json!({"behavior":"allow","updatedInput":{"command":"cargo test"},"updatedPermissions":[local]})
    );
}

#[test]
fn a_written_refusal_reason_becomes_claude_codes_deny_message() {
    use sage_acp_protocol::permissions::DenyReason;
    let mut runtime = ready();
    assert!(runtime.capabilities().unwrap().permission_reject_reason);
    let (request_id, payload) = bash_card(&mut runtime, json!([]));
    assert!(matches!(
        payload,
        NormalizedPayload::PermissionRequest {
            accepts_deny_reason: true,
            ..
        }
    ));
    let reason = DenyReason::parse(" Run only the parser tests ").unwrap();
    let sdk = body(&resolve(
        &mut runtime,
        &request_id,
        PermissionDecision::Deny(reason),
    ));
    assert_eq!(
        sdk["response"]["response"],
        json!({"behavior":"deny","message":"Run only the parser tests"})
    );
}

#[test]
fn approving_a_plan_leaves_plan_mode_for_the_mode_the_user_picked() {
    for (decision, mode) in [
        (PermissionDecision::AllowOnce, "default"),
        (PermissionDecision::ALLOW_ALWAYS, "acceptEdits"),
        (PermissionDecision::DENY, "plan"),
    ] {
        let mut runtime = ready();
        send(&mut runtime, ask("Plan the fix"));
        let input = json!({"plan":"1. Fix the bug"});
        feed(
            &mut runtime,
            tool_use("m", "p1", "ExitPlanMode", input.clone()),
        );
        let request = can_use_tool("cli-p", "ExitPlanMode", "p1", input.clone());
        let request_id = card(&feed(&mut runtime, request), "plan card");
        let sdk = body(&resolve(&mut runtime, &request_id, decision));
        let expected = if mode == "plan" {
            json!({"behavior":"deny","message":"The user chose to keep planning. Stop and wait for the user to say what to change."})
        } else {
            json!({"behavior":"allow","updatedInput":input,
                "updatedPermissions":[{"type":"setMode","mode":mode,"destination":"session"}]})
        };
        assert_eq!(sdk["response"]["response"], expected);
    }
}

#[test]
fn a_new_launch_names_its_session_and_a_resume_names_the_stored_one() {
    let runtime = runtime();
    let launch = runtime.launch.as_ref().unwrap();
    assert!(!launch.resume);
    assert!(uuid::Uuid::parse_str(&launch.session_id).is_ok());
    let mut resumed = super::tests::runtime();
    resumed.bind_activation(&ActivationMode::Resume {
        external_session_id: sage_acp_protocol::intent::ExternalId::new("externalSessionId", "s-9")
            .unwrap(),
        native_root: "/w".into(),
        model: Some(sage_acp_protocol::intent::ModelId::new("modelId", "opus").unwrap()),
        rewind_at: None,
    });
    let launch = resumed.launch.as_ref().unwrap();
    let named = (
        launch.session_id.as_str(),
        launch.resume,
        launch.model.as_deref(),
    );
    assert_eq!(named, ("s-9", true, Some("opus")));
}

#[test]
fn a_prompt_claude_code_never_received_frees_the_next_prompt() {
    let mut runtime = ready();
    let prompt = |text: &str| prompt_command(text, text, SessionAccessMode::Ask);
    let egress = runtime.command(prompt("first")).unwrap();
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::QueueRejected)
        .unwrap();
    assert!(runtime.sent.is_empty());
    let user = send(&mut runtime, prompt("second"));
    assert_eq!(user["message"]["content"][0]["text"], "second");
}

#[test]
fn an_edit_result_with_a_long_patch_finishes_its_row_instead_of_failing_the_session() {
    let mut runtime = ready();
    send(&mut runtime, ask("Rewrite it"));
    feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"/w/a.rs","content":"new"}}]}}),
    );
    let lines: Vec<String> = (0..600).map(|line| format!("-old {line}")).collect();
    let result = frame(
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"The file /w/a.rs has been updated."}]},
        "tool_use_result":{"type":"update","structuredPatch":[{"oldStart":1,"oldLines":600,"newStart":1,"newLines":1,"lines":lines}]}}),
    );
    assert!(sage_acp_core::transport::validate_structure(&result).is_err());
    let discarded = runtime.discard_invalid_response(&result).unwrap();
    let (events, _) = discarded.into_parts();
    assert!(!absorbed(&events), "{events:?}");

    let tools: Vec<String> = (0..600).map(|tool| format!("tool-{tool}")).collect();
    let request = frame(
        json!({"type":"control_request","request_id":"r9","request":{"subtype":"can_use_tool","tool_name":"mcp__x__y","input":{"items":tools}}}),
    );
    assert!(sage_acp_core::transport::validate_structure(&request).is_err());
    let discarded = runtime.discard_invalid_response(&request).unwrap();
    let (_, egress) = discarded.into_parts();
    assert_eq!(body(&egress[0])["response"]["subtype"], "error");
}

fn prompted() -> ClaudeSdkRuntime {
    let mut runtime = ready();
    send(&mut runtime, ask("Fetch them all"));
    runtime
}

#[test]
fn subagent_and_parallel_approvals_past_the_card_limit_keep_the_session() {
    let mut runtime = prompted();
    feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"task","name":"Task","input":{"prompt":"look"}}]}}),
    );
    let fetch = |n: usize| {
        let input = json!({"url":"https://example.com"});
        can_use_tool(&format!("cli-{n}"), "WebFetch", &format!("sub-{n}"), input)
    };
    let mut cards = Vec::new();
    for n in 0..34 {
        let (events, egress) = ingest(&mut runtime, fetch(n));
        match card_of(&events) {
            Some(card) => cards.push(card),
            None => {
                assert!(n >= 32, "approval {n} has a card");
                assert_eq!(body(&egress[0])["response"]["response"]["behavior"], "deny");
            }
        }
    }
    assert_eq!(cards.len(), 32);
    let finished = feed(
        &mut runtime,
        json!({"type":"user","parent_tool_use_id":"task","message":{"content":[{"type":"tool_result","tool_use_id":"sub-0","content":"page"}]}}),
    );
    assert!(!absorbed(&finished), "{finished:?}");
    let token = resolve(&mut runtime, &cards[1], PermissionDecision::AllowOnce).into_token();
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime.resolve_egress(token.clone(), resolution).unwrap();
    }
    let events = feed(&mut runtime, fetch(10));
    assert!(card_of(&events).is_some());
}

#[test]
fn a_turn_end_too_large_to_read_still_ends_the_turn() {
    let mut runtime = prompted();
    let denials: Vec<Value> = (0..600)
        .map(|n| json!({"tool_name": format!("t{n}")}))
        .collect();
    let result = frame(
        json!({"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":1,"output_tokens":2},"permission_denials":denials}),
    );
    assert!(sage_acp_core::transport::validate_structure(&result).is_err());
    let discarded = runtime.discard_invalid_response(&result).unwrap();
    assert!(completed(&discarded.into_parts().0));
}

#[test]
fn a_turn_ends_cleanly_after_claude_code_withdraws_an_approval() {
    let mut runtime = prompted();
    feed(
        &mut runtime,
        can_use_tool("cli-1", "Bash", "t1", json!({"command":"ls"})),
    );
    let cancel = json!({"type":"control_cancel_request","request_id":"cli-1"});
    let withdrawn = feed(&mut runtime, cancel);
    assert!(withdrawn.iter().any(|event| matches!(
        event,
        AdapterEvent::PermissionResolved {
            state: sage_acp_protocol::lifecycle::ServerRequestState::Cancelled,
            ..
        }
    )));
    assert!(completed(&feed(&mut runtime, ended_bare())));
}

#[test]
fn a_turn_that_ends_with_an_approval_still_open_cancels_its_card_first() {
    let mut runtime = prompted();
    feed(
        &mut runtime,
        can_use_tool("cli-1", "Bash", "t1", json!({"command":"ls"})),
    );
    let ended = feed(&mut runtime, ended_bare());
    let resolved = ended
        .iter()
        .position(|event| matches!(event, AdapterEvent::PermissionResolved { .. }))
        .expect("the open card is cancelled");
    assert!(resolved < ended.len() - 1);
    assert!(completed(&ended));
}

#[test]
fn a_compaction_reaches_the_store_as_a_session_activity() {
    let mut runtime = prompted();
    let compacting = json!({"type":"system","subtype":"status","status":"compacting"});
    let events = feed(&mut runtime, compacting);
    assert!(matches!(
        events[..],
        [AdapterEvent::Session {
            event: sage_acp_protocol::intent::session_event::SessionScopedEvent::Activity(_),
            ..
        }]
    ));
}

#[test]
fn claudes_questions_become_a_question_card_and_the_answers_return_as_its_input() {
    use sage_acp_protocol::intent::user_input::UserInputAnswers;
    let mut runtime = prompted();
    feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"ask1","name":"AskUserQuestion","input":{}}]}}),
    );
    let input = json!({"questions":[
        {"question":"Which test runner?","header":"Runner","multiSelect":false,
         "options":[{"label":"Vitest","description":"Fast"},{"label":"Jest","description":"Familiar"}]},
        {"question":"Which checks?","header":"Checks","multiSelect":true,
         "options":[{"label":"Lint","description":""},{"label":"Tests","description":""}]}]});
    let request = can_use_tool("cli-q", "AskUserQuestion", "ask1", input.clone());
    let events = feed(&mut runtime, request);
    let (request_id, questions) = events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                external_request_id,
                payload: NormalizedPayload::PermissionRequest { user_input, .. },
                ..
            } => Some((external_request_id.clone(), user_input.clone())),
            _ => None,
        })
        .expect("question card");
    let questions = questions.expect("the card asks questions");
    let asked = questions.questions.as_slice();
    assert_eq!(asked[0].question.as_str(), "Which test runner?");
    assert!(asked[1].multi_select);
    let answers: UserInputAnswers = serde_json::from_value(json!([
        {"questionId":"q0","selectedOption":"Vitest"},
        {"questionId":"q1","selectedOptions":["Lint","Tests"],"text":"Types"}]))
    .unwrap();
    let decision = PermissionDecision::Answer(answers);
    let sdk = body(&resolve(&mut runtime, request_id.as_str(), decision));
    let response = &sdk["response"]["response"];
    assert_eq!(response["behavior"], "allow");
    assert_eq!(
        response["updatedInput"]["answers"],
        json!({"Which test runner?":"Vitest","Which checks?":"Lint, Tests, Types"})
    );
    assert_eq!(response["updatedInput"]["questions"], input["questions"]);
}

#[test]
fn a_subagent_fills_its_own_transcript_under_a_collaboration_row() {
    let mut runtime = prompted();
    let spawned = feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_task","name":"Agent",
            "input":{"description":"Find the tests","prompt":"List the test files","subagent_type":"Explore"}}]}}),
    );
    let collaboration = |events: &[AdapterEvent], state: &str| {
        let row = events.iter().find_map(|event| match event {
            AdapterEvent::ChildThreadItem {
                payload:
                    NormalizedPayload::Collaboration {
                        agent_states,
                        receiver_labels,
                        ..
                    },
                child_thread_id,
                ..
            } => Some((
                child_thread_id.as_str().to_owned(),
                receiver_labels.as_slice()[0].as_str().to_owned(),
                agent_states.as_slice()[0].1.as_str().to_owned(),
            )),
            _ => None,
        });
        let expected = ("toolu_task".into(), "Find the tests".into(), state.into());
        assert_eq!(row, Some(expected));
    };
    collaboration(&spawned, "running");
    assert!(spawned.iter().any(|event| matches!(event,
        AdapterEvent::ChildLiveItem { item_id, role: Some(sage_acp_protocol::codex_protocol::ChildTextRole::User), .. }
            if item_id.as_str() == "prompt")));
    let inner = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"s1","content":[
            {"type":"text","text":"Looking"},
            {"type":"tool_use","id":"sub-1","name":"Glob","input":{"pattern":"**/*.test.ts"}}]}}),
    );
    let live = |event: &&AdapterEvent| matches!(event, AdapterEvent::ChildLiveItem { .. });
    assert_eq!(inner.iter().filter(live).count(), 2, "{inner:?}");
    assert!(
        inner.iter().any(|event| matches!(event,
            AdapterEvent::ChildLiveItem { payload: NormalizedPayload::Text { text }, .. }
                if text.as_str() == "Looking")),
        "a finished block shows whole at once: {inner:?}"
    );
    let result = feed(
        &mut runtime,
        json!({"type":"user","parent_tool_use_id":"toolu_task","message":{"content":[{"type":"tool_result","tool_use_id":"sub-1","content":"a.test.ts"}]}}),
    );
    assert!(result.iter().any(|event| matches!(event,
        AdapterEvent::ChildLiveItem { item_id, lifecycle, .. }
            if item_id.as_str() == "sub-1" && lifecycle.is_terminal())));
    let ended = feed(
        &mut runtime,
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_task","content":"a.test.ts"}]}}),
    );
    collaboration(&ended, "completed");
    assert!(ended.iter().any(|event| matches!(
        event,
        AdapterEvent::ChildTurnStatus {
            status: TurnState::Completed,
            ..
        }
    )));
    let late = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"s2","content":[{"type":"text","text":"late"}]}}),
    );
    assert!(absorbed(&late), "{late:?}");
}

fn launch_background_agent(runtime: &mut ClaudeSdkRuntime) {
    feed(
        runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_bg","name":"Agent",
            "input":{"description":"Find the model source","prompt":"Find it","run_in_background":true}}]}}),
    );
}

fn background_launched() -> Value {
    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_bg",
        "content":"Async agent launched successfully."}]},
        "tool_use_result":{"status":"async_launched","agentId":"a1","description":"Find the model source","prompt":"Find it"}})
}

fn spawn_row(events: &[AdapterEvent]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, AdapterEvent::ChildThreadItem { .. }))
}

#[test]
fn a_background_subagent_streams_past_its_launch_and_the_turn_until_its_task_settles() {
    let mut runtime = prompted();
    launch_background_agent(&mut runtime);
    feed(
        &mut runtime,
        json!({"type":"system","subtype":"task_started","task_id":"t1","tool_use_id":"toolu_bg",
            "description":"Find the model source","subagent_type":"general-purpose","is_backgrounded":true}),
    );
    let child_ended = |events: &[AdapterEvent]| {
        events
            .iter()
            .any(|event| matches!(event, AdapterEvent::ChildTurnStatus { .. }))
    };
    let launched = feed(&mut runtime, background_launched());
    assert!(!child_ended(&launched), "{launched:?}");
    let finished = feed(&mut runtime, finished());
    assert!(turn_ended(&finished));
    assert!(!child_ended(&finished), "{finished:?}");

    let inner = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":"toolu_bg","uuid":"u1","message":{"id":"s1","content":[
            {"type":"text","text":"Searching"}]}}),
    );
    let second = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":"toolu_bg","uuid":"u2","message":{"id":"s1","content":[
            {"type":"tool_use","id":"sub-1","name":"Grep","input":{"pattern":"model/list"}}]}}),
    );
    let live: Vec<_> = inner
        .iter()
        .chain(&second)
        .filter_map(|event| match event {
            AdapterEvent::ChildLiveItem { item_id, .. } => Some(item_id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(live, ["u1:0", "sub-1"]);

    let settled = feed(
        &mut runtime,
        json!({"type":"system","subtype":"task_notification","task_id":"t1","tool_use_id":"toolu_bg",
            "status":"completed","output_file":"","summary":"Found it"}),
    );
    assert!(settled.iter().any(|event| matches!(
        event,
        AdapterEvent::ChildTurnStatus { child_thread_id, status: TurnState::Completed, .. }
            if child_thread_id.as_str() == "toolu_bg"
    )));
    assert!(
        !spawn_row(&settled),
        "the finished turn's spawn row is not rewritten: {settled:?}"
    );
    assert!(settled.iter().any(|event| matches!(
        event,
        AdapterEvent::ChildLiveItem { item_id, lifecycle, .. }
            if item_id.as_str() == "sub-1" && lifecycle.is_terminal()
    )));
}

#[test]
fn a_background_subagent_settling_during_a_later_turn_leaves_the_old_spawn_row_alone() {
    let mut runtime = prompted();
    launch_background_agent(&mut runtime);
    feed(&mut runtime, background_launched());
    feed(&mut runtime, finished());
    let next = prompt_command("And now this", "client-2", SessionAccessMode::Ask);
    send(&mut runtime, next);
    let settled = feed(
        &mut runtime,
        json!({"type":"system","subtype":"task_notification","task_id":"a1",
            "status":"failed","output_file":"","summary":"Gave up"}),
    );
    assert!(
        settled.iter().any(|event| matches!(
            event,
            AdapterEvent::ChildTurnStatus { child_thread_id, status: TurnState::Failed, .. }
                if child_thread_id.as_str() == "toolu_bg"
        )),
        "{settled:?}"
    );
    assert!(
        !spawn_row(&settled),
        "the earlier turn's spawn row is not rewritten in this one: {settled:?}"
    );
}

#[test]
fn a_prompt_larger_than_an_ordinary_frame_is_sent_as_a_prompt_frame() {
    let ordinary = sage_core::limits::LIMITS.wire.frame_bytes as usize;
    let user = json!({"type":"user","message":{"content":"x".repeat(ordinary)}});
    assert!(sdk_frame(&user).is_ok());
    let control = json!({"type":"control_request","request":{"note":"x".repeat(ordinary)}});
    assert!(sdk_frame(&control).is_err());
}

fn steer(runtime: &mut ClaudeSdkRuntime, text: &str) -> (Value, u64) {
    let egress = runtime.command(steer_command(text, "client-2")).unwrap();
    let request_id = egress.token().request_id().unwrap();
    (deliver(runtime, egress), request_id)
}

fn turn_ended(events: &[AdapterEvent]) -> bool {
    events.iter().any(
        |event| matches!(event, AdapterEvent::Turn { state, .. } if *state != TurnState::Running),
    )
}

#[test]
fn a_message_sent_while_claude_works_is_accepted_and_keeps_the_turn_open() {
    let mut runtime = prompted();
    assert!(runtime.capabilities().unwrap().active_turn_steer);
    let (user, request_id) = steer(&mut runtime, "Only the first page");
    assert_eq!(user["message"]["content"][0]["text"], "Only the first page");
    let uuid = user["uuid"].as_str().unwrap().to_owned();
    let lifecycle = |state: &str, event: &str| json!({"type":"command_lifecycle","command_uuid":uuid,"state":state,"uuid":event});
    let queued = feed(&mut runtime, lifecycle("queued", "e1"));
    assert!(matches!(
        queued[..],
        [AdapterEvent::SteerResponse { request_id: id, accepted: true }] if id == request_id
    ));
    let first = feed(&mut runtime, finished());
    assert!(!turn_ended(&first), "the waiting message runs in this turn");
    let started = feed(&mut runtime, lifecycle("started", "e2"));
    assert!(
        !started
            .iter()
            .any(|event| matches!(event, AdapterEvent::SteerResponse { .. })),
        "accepted once"
    );
    assert!(completed(&feed(&mut runtime, finished())));
}

#[test]
fn a_message_never_written_is_forgotten_and_one_after_the_turn_is_refused() {
    let mut runtime = prompted();
    let egress = runtime.command(steer_command("lost", "client-2")).unwrap();
    let request_id = egress.token().request_id().unwrap();
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::QueueRejected)
        .unwrap();
    let end = feed(&mut runtime, finished());
    assert!(end.iter().any(|event| matches!(
        event,
        AdapterEvent::SteerResponse { request_id: id, accepted: false } if *id == request_id
    )));
    assert!(turn_ended(&end));
    assert!(matches!(
        runtime.command(steer_command("late", "client-3")),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn compact_runs_as_claude_codes_own_command_and_ends_its_turn() {
    let mut runtime = ready();
    assert!(runtime.capabilities().unwrap().native_session_compact);
    let mut prompt = Prompt::new("sessionAction", "/compact").unwrap();
    prompt.action = Some(sage_acp_core::session_action::SessionAction::Compact {});
    let command = prompt_command_with(prompt, "client-1", SessionAccessMode::Ask);
    let user = send(&mut runtime, command);
    assert_eq!(user["message"]["content"][0]["text"], "/compact");
    let mut events = Vec::new();
    for sdk in [
        json!({"type":"system","subtype":"status","status":"compacting"}),
        json!({"type":"system","subtype":"status","status":null}),
        json!({"type":"system","subtype":"init","session_id":"x"}),
        json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":900}}),
        json!({"type":"user","parent_tool_use_id":null,"isReplay":false,"message":{"role":"user","content":"This session is being continued from a previous conversation. Summary: secret plans"}}),
        json!({"type":"user","parent_tool_use_id":null,"isReplay":true,"message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"}}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"","num_turns":0,"usage":{}}),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    assert!(
        !format!("{events:?}").contains("secret plans"),
        "the summary stays Claude Code's own"
    );
    let session = |event: &AdapterEvent| matches!(event, AdapterEvent::Session { .. });
    assert!(events.iter().any(session));
    assert!(completed(&events));
}

#[test]
fn a_session_forks_through_claude_code_and_holds_nothing_to_release() {
    use sage_acp_core::goal::NativeRpcReply;
    let mut runtime = ready();
    let capabilities = runtime.capabilities().unwrap();
    assert!(capabilities.rewind.fork_at);
    let egress = runtime.fork_session().unwrap();
    let sdk = deliver(&mut runtime, egress);
    assert!(runtime.native_rpc_pending());
    reply(&mut runtime, &sdk, json!({}));
    assert_eq!(
        runtime.take_native_rpc_reply(),
        Some(NativeRpcReply::Rejected)
    );
    let fork = sage_acp_protocol::intent::ExternalId::new("externalSessionId", "f").unwrap();
    assert!(matches!(runtime.release_fork(&fork, true), Ok(None)));
    assert_eq!(
        runtime.take_native_rpc_reply(),
        Some(NativeRpcReply::Released)
    );
    assert!(runtime.defer_fork_release(&fork, true));
    assert_eq!(
        runtime.take_native_rpc_reply(),
        Some(NativeRpcReply::Released)
    );
}

#[test]
fn mcp_servers_list_through_claude_code_and_an_abandoned_list_frees_the_session() {
    use sage_acp_core::goal::NativeRpcReply;
    use sage_acp_protocol::session_control::SessionControl;
    let mut runtime = ready();
    let list = |runtime: &mut ClaudeSdkRuntime| {
        let egress = runtime
            .session_control(&SessionControl::ReadMcpServers)
            .unwrap();
        let sdk = deliver(runtime, egress);
        assert_eq!(sdk["request"]["subtype"], "mcp_status");
        sdk
    };
    let first = list(&mut runtime);
    assert!(runtime.native_rpc_pending());
    runtime.abandon_passive_read();
    assert!(!runtime.native_rpc_pending());
    let late = reply(&mut runtime, &first, json!({"mcpServers": []}));
    assert!(absorbed(&late), "{late:?}");
    assert_eq!(runtime.take_native_rpc_reply(), None);
    let second = list(&mut runtime);
    reply(
        &mut runtime,
        &second,
        json!({"mcpServers": [{"name": "files", "status": "connected", "tools": [{"name": "read"}]}]}),
    );
    let Some(NativeRpcReply::McpServers(inventory)) = runtime.take_native_rpc_reply() else {
        panic!("a server list")
    };
    assert_eq!(inventory.servers[0].tools, 1);
    assert!(inventory.actions.reconnect && !inventory.actions.reload);
}

#[test]
fn usage_limits_read_through_claude_code_and_an_api_key_account_reports_none() {
    use sage_acp_core::goal::NativeRpcReply;
    use sage_acp_protocol::usage::UsageState;
    let mut runtime = ready();
    let usage = runtime.usage().expect("Claude Code reports usage");
    let read = |runtime: &mut ClaudeSdkRuntime, response: Value| {
        let egress = runtime.read_usage().unwrap();
        let sdk = deliver(runtime, egress);
        let expected = json!({"subtype": "get_usage", "skip_behaviors": true});
        assert_eq!(sdk["request"], expected);
        reply(runtime, &sdk, response);
    };
    read(
        &mut runtime,
        json!({"subscription_type": "pro", "rate_limits_available": true, "rate_limits": {
            "five_hour": {"utilization": 1, "resets_at": "2026-11-12T17:20:00Z"},
        }}),
    );
    assert_eq!(
        runtime.take_native_rpc_reply(),
        Some(NativeRpcReply::UsageRead)
    );
    let UsageState::Usage { snapshot } = usage.state() else {
        panic!("a usage snapshot")
    };
    assert_eq!(snapshot.plan.as_deref(), Some("Pro"));
    assert_eq!(snapshot.windows[0].resets_at, Some(1_794_504_000));
    read(
        &mut runtime,
        json!({"subscription_type": null, "rate_limits_available": false, "rate_limits": null}),
    );
    assert_eq!(usage.state(), UsageState::Unsupported);
}

#[test]
fn a_command_longer_than_a_tool_label_keeps_the_session_and_clips_its_label() {
    const COMMAND: &str = r#"Get-ChildItem src-tauri\src -Directory | Select -Expand Name; "---"; Get-ChildItem src-tauri\src -Recurse -File | ? { $_.Name -match 'claude' } | % { $_.FullName.Replace((Get-Location).Path,'') + "  " + (Get-Content $_.FullName | Measure-Object -Line).Lines }; "---FEATURES"; Get-ChildItem src\features -Directory | Select -Expand Name; "--- PTY/terminal"; Get-ChildItem src-tauri\src -Recurse -File | ? { $_.FullName -match 'pty|terminal' } | Select -First 10 | % { $_.FullName.Replace((Get-Location).Path,'') }; "--- acp runtimes"; Get-ChildItem src-tauri\src\acp -Directory -Recurse | Select -First 40 | % { $_.FullName.Replace((Get-Location).Path,'') }"#;
    let mut runtime = prompted();
    let events = feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_1","name":"PowerShell","input":{"command":COMMAND,"description":"Survey Rust modules"}}]}}),
    );
    let (label, input_summary) = events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        label,
                        input_summary,
                        ..
                    },
                ..
            } => Some((label.as_str(), input_summary.as_ref().map(|s| s.as_str()))),
            _ => None,
        })
        .expect("the command reaches the store as a tool row");
    assert_eq!(label.len(), 512);
    assert!(COMMAND.starts_with(label.trim_end_matches('\u{2026}')));
    assert!(label.ends_with('\u{2026}'));
    assert_eq!(input_summary, Some(COMMAND));
}

#[test]
fn a_run_claude_code_starts_after_a_background_task_becomes_a_turn_sage_names() {
    let mut runtime = prompted();
    assert!(turn_ended(&feed(&mut runtime, finished())));

    feed(
        &mut runtime,
        json!({"type":"system","subtype":"task_notification","task_id":"a1",
            "status":"completed","output_file":"","summary":"Done"}),
    );
    let started = feed(&mut runtime, run_start());
    let [AdapterEvent::TurnStarted { id }] = &started[..] else {
        panic!("a started turn: {started:?}");
    };
    assert!(id.turn_id.is_none() && id.turn_client_message_id.is_none());
    let early = json!({"type":"result","subtype":"success","usage":{}});
    assert!(
        runtime.ingest(&frame(early), &Mapper).is_err(),
        "nothing more is read before Sage opens the turn"
    );

    let client = RequiredText::new("client", "turn-harness").unwrap();
    let adopted = runtime.adopt_turn(client.clone(), &Mapper).unwrap();
    let (adopted, egress) = adopted.into_parts();
    assert!(egress.is_empty());
    assert!(!turn_ended(&adopted));

    let mut events = feed(
        &mut runtime,
        json!({"type":"stream_event","parent_tool_use_id":null,"event":{
            "type":"content_block_delta","index":0,
            "delta":{"type":"text_delta","text":"The agent found it."}}}),
    );
    events.extend(feed(
        &mut runtime,
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
            "usage":{"input_tokens":3,"output_tokens":4}}),
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        AdapterEvent::Item { id, payload: NormalizedPayload::Text { text }, .. }
            if text.as_str() == "The agent found it."
                && id.turn_client_message_id.as_ref() == Some(&client)
    )));
    assert!(matches!(
        events.last(),
        Some(AdapterEvent::Turn { id, state: TurnState::Completed })
            if id.turn_client_message_id.as_ref() == Some(&client)
    ));
}

fn background_bash() -> Value {
    can_use_tool("r7", "Bash", "toolu_sub", json!({"command":"ls"}))
}

fn adopt(runtime: &mut ClaudeSdkRuntime, client: &RequiredText<512>) -> Vec<AdapterEvent> {
    let adopted = runtime.adopt_turn(client.clone(), &Mapper).unwrap();
    adopted.into_parts().0
}

fn delivered(runtime: &mut ClaudeSdkRuntime, expected: &str) -> Vec<AdapterEvent> {
    let delivered = runtime.answers_delivered(&Mapper).unwrap();
    delivered.expect(expected).into_parts().0
}

fn completed_for(events: &[AdapterEvent], client: &RequiredText<512>) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            AdapterEvent::Turn { id, state: TurnState::Completed }
                if id.turn_client_message_id.as_ref() == Some(client)
        )
    })
}

#[test]
fn an_approval_a_background_subagent_asks_with_no_turn_open_starts_one() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    let ask = runtime.ingest(&frame(background_bash()), &Mapper).unwrap();
    assert!(ask.egress().is_empty(), "nothing is declined");
    assert!(turn_started(ask.events()));
    let events = adopt(
        &mut runtime,
        &RequiredText::new("client", "turn-harness").unwrap(),
    );
    assert!(card_of(&events).is_some());
}

fn run_start() -> Value {
    json!({"type":"system","subtype":"init","session_id":"s"})
}

fn finished() -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"usage":{}})
}

fn one_interrupt(egress: &[AdapterEgress]) -> &AdapterEgress {
    let [interrupt] = egress else {
        panic!("one interrupt, not {}", egress.len());
    };
    assert!(interrupt.token().idle_writable());
    interrupt
}

#[test]
fn a_run_claude_code_starts_outside_the_chats_mode_is_interrupted_and_read_unseen() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    let mode = |mode: &str| json!({"type":"system","subtype":"status","status":null,"permissionMode":mode});
    feed(&mut runtime, mode("acceptEdits"));
    let (events, egress) = ingest(&mut runtime, run_start());
    assert!(absorbed(&events), "{events:?}");
    let sdk = body(one_interrupt(&egress));
    assert_eq!(sdk["request"]["subtype"], "interrupt");
    let hidden = feed(
        &mut runtime,
        json!({"type":"stream_event","parent_tool_use_id":null,"event":{
            "type":"content_block_delta","index":0,
            "delta":{"type":"text_delta","text":"Hidden"}}}),
    );
    assert!(absorbed(&hidden), "{hidden:?}");
    assert!(absorbed(&feed(&mut runtime, finished())));

    feed(&mut runtime, mode("default"));
    assert!(turn_started(&feed(&mut runtime, run_start())));
}

#[test]
fn a_started_turn_sage_refuses_is_interrupted_by_a_frame_written_between_turns() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    assert!(turn_started(&feed(&mut runtime, run_start())));
    let egress = runtime.decline_turn().unwrap();
    one_interrupt(&egress);
    let late = RequiredText::new("client", "late").unwrap();
    assert!(runtime.adopt_turn(late, &Mapper).is_err());
    assert!(absorbed(&feed(&mut runtime, finished())));
}

#[test]
fn a_turn_opened_for_an_approval_ends_once_its_answer_is_delivered() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    assert!(turn_started(&feed(&mut runtime, background_bash())));
    let client = RequiredText::new("client", "turn-approval").unwrap();
    let request_id = card(&adopt(&mut runtime, &client), "approval card");
    let token = resolve(&mut runtime, &request_id, PermissionDecision::AllowOnce).into_token();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .unwrap();
    assert!(runtime.answers_delivered(&Mapper).unwrap().is_none());
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .unwrap();

    let events = delivered(&mut runtime, "the approval's turn ends");
    assert!(completed_for(&events, &client));
    assert!(turn_started(&feed(&mut runtime, run_start())));
}

#[test]
fn a_run_claude_code_starts_runs_in_the_mode_sage_last_selected() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    assert_eq!(runtime.harness_turn_mode(), None, "no run has started");
    assert!(turn_started(&feed(&mut runtime, run_start())));
    assert_eq!(runtime.harness_turn_mode(), Some("default"));
}

#[test]
fn a_turn_opened_for_an_approval_claude_code_withdraws_ends_in_the_same_read() {
    let mut runtime = prompted();
    feed(&mut runtime, finished());
    feed(&mut runtime, background_bash());
    let client = RequiredText::new("client", "turn-approval").unwrap();
    runtime.adopt_turn(client.clone(), &Mapper).unwrap();
    let cancel = json!({"type":"control_cancel_request","request_id":"r7"});
    assert!(completed_for(&feed(&mut runtime, cancel), &client));
}

fn background_card_row(
    decision: PermissionDecision,
) -> Option<sage_acp_protocol::lifecycle::ToolState> {
    let mut runtime = prompted();
    feed(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"m-a","content":[{"type":"tool_use",
            "id":"toolu_a","name":"Agent","input":{"description":"Look","prompt":"Look"}}]}}),
    );
    feed(
        &mut runtime,
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_a",
            "content":"Async agent launched successfully."}]},
            "tool_use_result":{"status":"async_launched","agentId":"agent-1"}}),
    );
    feed(&mut runtime, finished());
    feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":"toolu_a","message":{"id":"m-sub",
            "content":[{"type":"tool_use","id":"toolu_make","name":"Bash","input":{"command":"make"}}]}}),
    );
    let make = json!({"command":"make"});
    feed(&mut runtime, can_use_tool("r7", "Bash", "toolu_make", make));
    let client = RequiredText::new("client", "turn-approval").unwrap();
    let request_id = card(&adopt(&mut runtime, &client), "approval card");
    let denied = matches!(decision, PermissionDecision::DENY);
    let token = resolve(&mut runtime, &request_id, decision).into_token();
    if denied {
        runtime.commit_mandatory_egress(&token).unwrap();
    }
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime.resolve_egress(token.clone(), resolution).unwrap();
    }
    let events = delivered(&mut runtime, "the card's turn ends");
    events.iter().rev().find_map(|event| match event {
        AdapterEvent::Item { tool_state, .. } => *tool_state,
        _ => None,
    })
}

#[test]
fn a_background_subagents_approval_card_row_ends_with_the_answer_not_the_turn() {
    use sage_acp_protocol::lifecycle::ToolState;
    let allowed = background_card_row(PermissionDecision::AllowOnce);
    assert_eq!(allowed, Some(ToolState::Completed));
    let denied = background_card_row(PermissionDecision::DENY);
    assert_eq!(denied, Some(ToolState::Declined));
}

#[test]
fn a_custom_goal_command_does_not_enable_or_dispatch_native_goals() {
    use sage_acp_core::goal::{GoalAction, GoalState};
    for builtin in [Value::Null, json!(false), json!("true")] {
        let mut sdk = runtime();
        let events = initialize_with(
            &mut sdk,
            catalog(json!([{"name":"goal","description":"Custom goal command","builtin":builtin}])),
        );
        assert!(
            matches!(&events[..], [AdapterEvent::Initialized { capabilities }] if !capabilities.goal.supported())
        );
        assert!(!sdk.capabilities().unwrap().goal.supported());
        assert_eq!(sdk.goal_state(), Some(&GoalState::Unsupported));
        let set = GoalAction::Set {
            objective: "Ship the release".into(),
        };
        for action in [set, GoalAction::ClearExisting] {
            assert!(matches!(
                sdk.prepare_goal_command(&action),
                Err(AdapterRuntimeError::UnsupportedCommand)
            ));
            assert!(sdk.take_native_rpc_reply().is_none());
        }
    }
}

#[test]
fn a_native_goal_cannot_dispatch_through_a_custom_catalog_entry() {
    use sage_acp_core::{command_list::AvailableCommand, goal::GoalAction};
    let mut sdk = runtime();
    let native = json!([{"name":"goal","description":"Native goal","builtin":true}]);
    initialize_with(&mut sdk, catalog(native));
    assert!(sdk.capabilities().unwrap().goal.set);
    let custom = json!({"name":"goal","description":"Custom goal"});
    let commands = vec![AvailableCommand::from_acp(&custom).unwrap()];
    sdk.available_commands().replace(Ok(commands)).unwrap();
    let set = GoalAction::Set {
        objective: "Ship the release".into(),
    };
    assert!(matches!(
        sdk.prepare_goal_command(&set),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
    assert!(sdk.take_native_rpc_reply().is_none());
}

fn goal_prompt(revision: u64, text: String, client: &str) -> AdapterCommand {
    let mut prompt = Prompt::new("command", text).unwrap();
    prompt.command_revision = Some(revision);
    prompt_command_with(prompt, client, SessionAccessMode::Ask)
}

#[test]
fn active_goal_replay_publishes_progress_and_clear_to_the_runtime_owner() {
    use sage_acp_core::goal::{GoalAction, GoalChannel, GoalState, NativeRpcReply};
    let mut sdk = runtime();
    let events = initialize_with(
        &mut sdk,
        catalog(
            json!([{"name":"goal","description":"Set a goal","argumentHint":"[<condition> | clear]","builtin":true}]),
        ),
    );
    assert!(
        matches!(&events[..], [AdapterEvent::Initialized { capabilities }] if capabilities.goal.set && capabilities.goal.clear && !capabilities.goal.observes && !capabilities.goal.pause)
    );
    open_session(&mut sdk);
    let native_session = sdk.launch.as_ref().unwrap().session_id.clone();
    let owner = owner("project-goal", "chat-goal");
    let channel = Arc::new(GoalChannel::default());
    channel.reserve(owner.clone());
    channel.publish(&owner);
    let mut runtime: NativeRuntime = NativeRuntime::new(sdk);
    runtime.attach_goal(owner.clone(), channel.clone());
    let ingest = |runtime: &mut NativeRuntime, sdk: Value| {
        runtime.ingest(&frame(sdk), &Mapper).unwrap();
    };
    let end_turn =
        || json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"});
    let set = || GoalAction::Set {
        objective: "Ship the release".into(),
    };
    assert_eq!(runtime.goal_state(), Some(&GoalState::Unavailable));
    let clear = runtime.prepare_goal_command(&GoalAction::ClearExisting);
    assert!(clear.unwrap());
    assert!(
        matches!(runtime.take_native_rpc_reply(), Some(NativeRpcReply::GoalCommand(command)) if command.input.as_str() == "clear")
    );
    assert!(runtime.prepare_goal_command(&set()).unwrap());
    let Some(NativeRpcReply::GoalCommand(command)) = runtime.take_native_rpc_reply() else {
        panic!("goal command")
    };
    let text = "/goal Ship the release".to_owned();
    let egress = runtime
        .command(goal_prompt(command.revision, text, "set-unobserved"))
        .unwrap();
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .unwrap();
    ingest(
        &mut runtime,
        json!({"type":"assistant","message":{"id":"goal-confirmation","role":"assistant","content":[{"type":"text","text":"Goal set: Ship the release"}]}}),
    );
    ingest(&mut runtime, end_turn());
    assert_eq!(runtime.goal_state(), Some(&GoalState::Unavailable));
    assert_eq!(channel.snapshot(&owner), Some(GoalState::Unavailable));
    for (value, expected) in [
        (
            json!({"condition":"Ship the release","iterations":3,"set_at":1795305600000_u64,"tokens_at_start":42,"last_reason":"Tests still failing"}),
            "goal",
        ),
        (Value::Null, "noGoal"),
        (
            json!({"condition":"x".repeat(4001),"iterations":0,"set_at":1,"tokens_at_start":0}),
            "unavailable",
        ),
    ] {
        ingest(
            &mut runtime,
            json!({"type":"active_goal","value":value,"uuid":"6fa716ae-a6c1-4a74-b270-1304d9f9c6be","session_id":native_session}),
        );
        let state = channel.snapshot(&owner).unwrap();
        assert_eq!(state.availability(), expected);
        if let GoalState::Goal { snapshot } = state {
            assert_eq!(snapshot.objective, "Ship the release");
            let progress = snapshot.progress.unwrap();
            let counts = (
                progress.iterations,
                progress.set_at,
                progress.tokens_at_start,
            );
            assert_eq!(counts, (3, 1795305600000, 42));
            assert_eq!(progress.last_reason.as_deref(), Some("Tests still failing"));
        }
    }
    for (action, expected) in [
        (set(), "Ship the release"),
        (GoalAction::ClearExisting, "clear"),
    ] {
        assert!(runtime.prepare_goal_command(&action).unwrap());
        let Some(NativeRpcReply::GoalCommand(command)) = runtime.take_native_rpc_reply() else {
            panic!("goal command")
        };
        let named = (command.name.as_str(), command.input.as_str());
        assert_eq!(named, ("goal", expected));
        assert!(command.revision > 0);
        let text = format!("/{} {}", command.name.as_str(), command.input.as_str());
        let egress = runtime
            .command(goal_prompt(command.revision, text, "goal-turn"))
            .unwrap();
        let sent = body(&egress);
        let goal_text = format!("/goal {expected}");
        assert_eq!(sent["message"]["content"][0]["text"], goal_text);
        runtime
            .resolve_egress(egress.into_token(), EgressResolution::Written)
            .unwrap();
        if expected != "clear" {
            let mut clear = Prompt::new("command", "/goal clear").unwrap();
            clear.command_revision = Some(command.revision);
            let egress = runtime
                .command(AdapterCommand::Steer {
                    prompt: clear,
                    client_message_id: RequiredText::new("client", "goal-clear").unwrap(),
                })
                .unwrap();
            let sent = body(&egress);
            assert_eq!(sent["message"]["content"][0]["text"], "/goal clear");
            runtime
                .resolve_egress(egress.into_token(), EgressResolution::Written)
                .unwrap();
            ingest(
                &mut runtime,
                json!({"type":"command_lifecycle","command_uuid":sent["uuid"],"state":"completed"}),
            );
        }
        ingest(&mut runtime, end_turn());
    }
    let pause = runtime.prepare_goal_command(&GoalAction::PauseExisting);
    assert!(pause.is_err());
    assert!(!ready().capabilities().unwrap().goal.supported());
}

#[test]
fn initialize_plugin_commands_keep_their_reported_namespace() {
    let mut runtime = runtime();
    initialize_with(
        &mut runtime,
        json!({
            "commands":[{"name":"codex:review","description":"(codex) Review changes"}],
            "current_permission_mode":"default", "models":[]
        }),
    );
    open_session(&mut runtime);
    let list = runtime.available_commands().snapshot();
    let plugin = list
        .commands
        .iter()
        .find(|command| command.name == "codex:review")
        .unwrap();
    let plugin_source = sage_acp_core::command_list::CommandSource::Plugin;
    assert_eq!(plugin.source, plugin_source);
    assert_eq!(plugin.source_label.as_deref(), Some("codex"));
}

#[test]
fn file_rewind_preview_is_declared_only_from_the_release_verified_to_honour_dry_run() {
    for (version, preview) in [
        ("2.1.325", false),
        ("2.1.326-beta.1", false),
        ("not a version", false),
        ("", false),
        ("2.1.326", true),
        ("2.1.330", true),
        ("2.2.0", true),
    ] {
        let capability = super::native::rewind_capability(version);
        assert_eq!(capability.effects.file_preview, preview, "{version}");
        assert!(capability.effects.files, "{version}");
    }
}

#[test]
fn files_claude_code_names_relative_to_its_cwd_resolve_under_it() {
    use sage_acp_core::goal::NativeRpcReply;
    let mut runtime = runtime();
    let cwd = std::env::temp_dir().join("sage-rewind-cwd");
    let elsewhere = std::env::temp_dir().join("elsewhere").join("b.rs");
    runtime.cwd = Some(cwd.clone());
    let plan = vec!["src/a.rs".into(), elsewhere.clone()];
    runtime.answered(Some(NativeRpcReply::FileRewindPlan(plan)), None);
    let resolved = vec![cwd.join("src/a.rs"), elsewhere];
    assert_eq!(
        runtime.native,
        Some(NativeRpcReply::FileRewindPlan(resolved))
    );
}

#[test]
fn an_expired_sign_in_is_refused_with_claude_codes_own_words_and_retry_first() {
    let mut runtime = prompted();
    feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":null,"error":"authentication_failed",
            "message":{"id":"synthetic","content":[{"type":"text","text":"Failed to authenticate."}]}}),
    );
    let text = "Failed to authenticate: OAuth session expired and could not be refreshed";
    let failed =
        json!({"type":"result","subtype":"success","is_error":true,"result":text,"usage":{}});
    let result = runtime.ingest(&frame(failed), &Mapper);
    assert!(matches!(result, Err(AdapterRuntimeError::SignInRequired)));
    let detail = runtime.refusal_detail().expect("refusal detail");
    assert_eq!(detail.message(), Some(text));
    let retry = detail.remediation().is_some_and(|h| h.starts_with("Retry"));
    assert!(retry, "{detail:?}");
}

#[test]
fn dense_sdk_tool_result_compacts_preserving_tool_outcome_and_live_turn() {
    use sage_acp_core::transport::StructuralError;
    let mut runtime = prompted();
    let assistant = frame(
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {
        "id": "msg-tool-1", "content": [{"type": "tool_use", "id": "call-dense-1",
        "name": "mcp_fetch", "input": { "url": "https://example.test/tree" }}]}}),
    );
    runtime.ingest(&assistant, &Mapper).expect("tool use");
    let dense_entries: Vec<Value> = (0..700)
        .map(|i| json!({"path": format!("src/f{i}.rs"), "mode": "100644"}))
        .collect();
    let dense_result = frame(
        json!({"type": "user", "parent_tool_use_id": null, "message": {
        "id": "msg-tool-res-1", "content": [{"type": "tool_result", "tool_use_id": "call-dense-1",
        "is_error": false, "content": { "tree": dense_entries }}]}}),
    );
    let invalid = runtime.validate_ingress(&dense_result);
    assert_eq!(invalid, Err(StructuralError::ArrayTooLarge));
    let recovered = runtime
        .recover_structural_frame(&dense_result, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense SDK tool result recovers cleanly");
    let item = |event: &AdapterEvent| matches!(event, AdapterEvent::Item { .. });
    assert!(
        recovered.events().iter().any(item),
        "tool update must project bounded output: {:?}",
        recovered.events()
    );
    assert!(
        runtime
            .recover_structural_frame(&dense_result, StructuralError::DuplicateKey, &Mapper)
            .is_err(),
        "non-density structural errors must fail closed"
    );
}
