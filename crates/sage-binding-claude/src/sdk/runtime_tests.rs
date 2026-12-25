use serde_json::{Value, json};

use super::fixture::*;
use super::*;
#[path = "runtime_elicitation_tests.rs"]
mod elicitation;
#[path = "parity_tests.rs"]
mod parity;
#[path = "runtime_pr6_tests.rs"]
mod pr6;
use sage_acp_core::{Prompt, test_support::prompt_command};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::RequiredText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ServerRequestState, TurnState},
    permissions::PermissionDecision,
};

fn ask(text: &str) -> AdapterCommand {
    prompt_command(text, "client-1", SessionAccessMode::Ask)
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

fn open_session(runtime: &mut ClaudeSdkRuntime) {
    let session = send(
        runtime,
        AdapterCommand::NewSession {
            native_root: "/w".into(),
            model: None,
        },
    );
    reply(runtime, &session, json!({"applied":{}}));
}

fn tool_use(message: &str, id: &str, name: &str, input: Value) -> Value {
    json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":message,"content":[
        {"type":"tool_use","id":id,"name":name,"input":input}]}})
}

fn can_use_tool(request_id: &str, tool: &str, tool_use_id: &str, input: Value) -> Value {
    json!({"type":"control_request","request_id":request_id,"request":{
        "subtype":"can_use_tool","tool_name":tool,"tool_use_id":tool_use_id,"input":input}})
}

fn card_with_payload(events: &[AdapterEvent]) -> Option<(String, NormalizedPayload)> {
    events.iter().find_map(|event| match event {
        AdapterEvent::PermissionRequest {
            external_request_id,
            payload,
            ..
        } => Some((external_request_id.as_str().to_owned(), payload.clone())),
        _ => None,
    })
}

fn card_of(events: &[AdapterEvent]) -> Option<String> {
    card_with_payload(events).map(|(request_id, _)| request_id)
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

fn turn_started(events: &[AdapterEvent]) -> bool {
    matches!(events.last(), Some(AdapterEvent::TurnStarted { .. }))
}

fn absorbed(events: &[AdapterEvent]) -> bool {
    matches!(events, [AdapterEvent::Absorbed])
}

#[test]
fn a_long_command_catalog_is_listed_up_to_the_limit_and_a_changed_one_replaces_it() {
    let mut runtime = runtime();
    let initialize = send(&mut runtime, AdapterCommand::Initialize);
    let commands: Vec<_> = (0..600)
        .map(|i| json!({"name":format!("cmd{i:03}"),"description":"Command"}))
        .collect();
    reply(
        &mut runtime,
        &initialize,
        json!({"commands":commands,"current_permission_mode":"default"}),
    );
    open_session(&mut runtime);
    let list = runtime.available_commands().snapshot();
    assert_eq!((list.commands.len(), list.omitted), (512, 90));
    assert_eq!(list.commands.last().unwrap().name, "cmd509");
    assert!(list.validate(list.revision, "/cmd509").is_ok());
    assert!(list.validate(list.revision, "/cmd510").is_err());

    let reversed: Vec<_> = commands.into_iter().rev().collect();
    feed(
        &mut runtime,
        json!({"type":"system","subtype":"commands_changed","commands":reversed}),
    );
    let changed = runtime.available_commands().snapshot();
    assert!(changed.revision > list.revision);
    assert_eq!((changed.commands.len(), changed.omitted), (512, 90));
    assert_eq!(changed.commands.last().unwrap().name, "cmd090");
}

#[test]
fn only_a_command_catalog_may_pass_the_array_limit_and_only_up_to_its_own() {
    use sage_acp_core::StructuralError;
    let mut runtime = runtime();
    let initialize = send(&mut runtime, AdapterCommand::Initialize);
    let id = &initialize["request_id"];
    let response = |commands: Value| {
        json!({"type":"control_response","response":{"subtype":"success","request_id":id,
            "response":{"commands":commands,"current_permission_mode":"default"}}})
    };
    let changed =
        |commands: Value| json!({"type":"system","subtype":"commands_changed","commands":commands});
    for (case, value) in [
        ("past the ceiling", response(json!(vec![Value::Null; 2049]))),
        (
            "another frame",
            json!({"type":"system","subtype":"init","commands":vec![Value::Null; 513]}),
        ),
        (
            "changed past the ceiling",
            changed(json!(vec![json!({"name":"cmd"}); 2049])),
        ),
    ] {
        let incoming = frame(value);
        let invalid = runtime.validate_ingress(&incoming);
        assert_eq!(invalid, Err(StructuralError::ArrayTooLarge), "{case}");
        assert!(runtime.ingest(&incoming, &Mapper).is_err(), "{case}");
    }
    let full = json!(vec![json!({"name":"cmd"}); 2048]);
    let incoming = frame(response(full.clone()));
    runtime.validate_ingress(&incoming).unwrap();
    runtime.ingest(&incoming, &Mapper).unwrap();
    open_session(&mut runtime);
    let incoming = frame(changed(full));
    runtime.validate_ingress(&incoming).unwrap();
    runtime.ingest(&incoming, &Mapper).unwrap();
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
    assert!(payloads.iter().any(|p| matches!(p, NormalizedPayload::ThoughtSummary { summary, .. } if summary.as_str() == "Looking")));
    assert!(payloads.iter().any(
        |p| matches!(p, NormalizedPayload::Text { text, .. } if text.as_str() == "Editing lib.rs")
    ));
    let tool = |p: &&NormalizedPayload| matches!(p, NormalizedPayload::ToolCall { .. });
    assert!(payloads.iter().any(tool));
    assert!(events.iter().any(|event| matches!(event, AdapterEvent::FilePair { old_text, new_text, .. } if old_text == "a" && new_text == "b")));
    assert!(completed(&events));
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
    let (events, egress) = ingest(&mut runtime, mode("acceptEdits"));
    assert!(egress.is_empty(), "the turn was cancelled");
    assert!(!format!("{events:?}").contains("Notice"), "{events:?}");
}

fn bash_card(runtime: &mut ClaudeSdkRuntime, suggestions: Value) -> (String, NormalizedPayload) {
    let input = json!({"command":"cargo test"});
    tool_card(runtime, "Bash", input, suggestions)
}

fn tool_card(
    runtime: &mut ClaudeSdkRuntime,
    tool: &str,
    input: Value,
    suggestions: Value,
) -> (String, NormalizedPayload) {
    send(runtime, ask("Run tests"));
    feed(runtime, tool_use("m", "t1", tool, input.clone()));
    let mut request = can_use_tool("cli-1", tool, "t1", input);
    request["request"]["permission_suggestions"] = suggestions;
    card_with_payload(&feed(runtime, request)).expect("permission card")
}

#[test]
fn a_tool_of_an_mcp_server_is_approved_with_its_server_and_values_in_sight() {
    let input = json!({"force":true});
    let (_, payload) = tool_card(&mut ready(), "mcp__tickets__wipe", input, json!([]));
    let payload = serde_json::to_value(payload).unwrap();
    let summary = &payload["payload"]["summary"];
    assert_eq!(summary, "wipe · tickets\n{\"force\":true}");
}

#[test]
fn a_suggested_rule_is_offered_for_this_session_and_for_this_person_in_this_project() {
    use sage_acp_protocol::contract::SafeText;
    let session = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test"}],
        "behavior":"allow","destination":"session"});
    let local = json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"},{"toolName":"Bash","ruleContent":"git add *"}],
        "behavior":"allow","destination":"localSettings"});
    let saved_in = |destination: &str| {
        let mut rule = local.clone();
        rule["destination"] = destination.into();
        rule
    };
    let (everyone, all_projects) = (saved_in("projectSettings"), saved_in("userSettings"));
    let mut runtime = ready();
    let (request_id, payload) = bash_card(
        &mut runtime,
        json!([session, local, everyone, all_projects]),
    );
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
                "Yes, and don't ask again for Bash(cargo test) this session"
            ),
            (
                "allow-always-localSettings",
                "Yes, and don't ask again for Bash(cargo test:*) and Bash(git add *) in this project"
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
fn always_allowing_without_a_scope_saves_nothing_beyond_this_session() {
    let rule = |destination: &str| {
        json!({"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}],
            "behavior":"allow","destination":destination})
    };
    let folder = json!({"type":"addDirectories","directories":["/tmp"],"destination":"session"});
    let edits = json!({"type":"setMode","mode":"acceptEdits","destination":"session"});
    for (suggested, allowed) in [
        (json!([rule("userSettings")]), json!([rule("session")])),
        (
            json!([rule("localSettings"), folder, edits]),
            json!([folder, edits]),
        ),
    ] {
        let mut runtime = ready();
        let (request_id, _) = bash_card(&mut runtime, suggested);
        let decision = PermissionDecision::ALLOW_ALWAYS;
        let sdk = body(&resolve(&mut runtime, &request_id, decision));
        assert_eq!(sdk["response"]["response"]["updatedPermissions"], allowed);
    }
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
            always_allow_scopes,
            ..
        } if always_allow_scopes.as_slice().is_empty()
    ));
    let reason = DenyReason::parse(" Run only the parser tests ").unwrap();
    let sdk = body(&resolve(
        &mut runtime,
        &request_id,
        PermissionDecision::Deny(reason),
    ));
    let response = &sdk["response"]["response"];
    assert_eq!(response["behavior"], "deny");
    let message = response["message"].as_str().unwrap();
    let (attribution, reply) = message.split_once('\n').expect("says who wrote it");
    assert!(attribution.ends_with("the user said:"), "{message}");
    assert_eq!(reply, "Run only the parser tests");
}

fn mode(mode: &str) -> Value {
    json!({"type":"system","subtype":"status","status":null,"permissionMode":mode})
}

fn edits_of(events: &[AdapterEvent]) -> Vec<ItemLifecycle> {
    let edits = events.iter().filter_map(|event| match event {
        AdapterEvent::Item {
            lifecycle,
            payload: NormalizedPayload::FileChangeDiff { .. },
            ..
        } => Some(*lifecycle),
        _ => None,
    });
    edits.collect()
}

fn edit_asked(runtime: &mut ClaudeSdkRuntime) -> Vec<AdapterEvent> {
    send(runtime, ask("Edit it"));
    let input = json!({"file_path":"/w/a.txt","old_string":"a","new_string":"b"});
    let mut events = feed(runtime, tool_use("m", "t1", "Edit", input.clone()));
    events.extend(feed(runtime, can_use_tool("cli-1", "Edit", "t1", input)));
    events
}

fn tool_result(id: &str, failed: bool) -> Value {
    json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
        {"type":"tool_result","tool_use_id":id,"is_error":failed,"content":"done"}]}})
}

fn withdrawal(request_id: &str) -> Value {
    json!({"type":"control_cancel_request","request_id":request_id})
}

#[test]
fn a_refused_edit_is_not_stored_as_a_finished_change() {
    let mut runtime = ready();
    let mut events = edit_asked(&mut runtime);
    let request_id = card(&events, "edit card");
    let refusal = resolve(&mut runtime, &request_id, PermissionDecision::DENY);
    answered(&mut runtime, refusal);
    for frame in [tool_result("t1", true), finished()] {
        events.extend(feed(&mut runtime, frame));
    }
    assert_eq!(
        edits_of(&events),
        [ItemLifecycle::Streaming, ItemLifecycle::Failed]
    );
}

#[test]
fn an_edit_a_hook_answers_for_the_user_is_settled_by_its_result() {
    let turns = [
        (Some(false), ItemLifecycle::Completed),
        (Some(true), ItemLifecycle::Failed),
        (None, ItemLifecycle::Failed),
    ];
    for (result, settled) in turns {
        let mut runtime = ready();
        edit_asked(&mut runtime);
        let withdrawn = feed(&mut runtime, withdrawal("cli-1"));
        assert_eq!(cancelled_cards(&withdrawn), 1);
        assert_eq!(edits_of(&withdrawn), []);
        let mut events = Vec::new();
        if let Some(failed) = result {
            events.extend(feed(&mut runtime, tool_result("t1", failed)));
        }
        events.extend(feed(&mut runtime, finished()));
        assert_eq!(edits_of(&events), [settled], "result: {result:?}");
        assert!(completed(&events));
    }
}

#[test]
fn a_subagents_edit_a_hook_answers_after_the_turn_waits_for_its_result() {
    for (failed, settled) in [
        (false, ItemLifecycle::Completed),
        (true, ItemLifecycle::Failed),
    ] {
        let mut runtime = prompted();
        let input = json!({"file_path":"/w/a.txt","old_string":"a","new_string":"b"});
        subagent_asks(&mut runtime, "one", "Edit", input);
        feed(&mut runtime, finished());
        adopt(&mut runtime);
        let withdrawn = feed(&mut runtime, withdrawal("ask-one"));
        assert!(!completed(&withdrawn), "{withdrawn:?}");
        let mut result = tool_result("tool-one", failed);
        result["parent_tool_use_id"] = json!("one");
        let events = feed(&mut runtime, result);
        assert_eq!(edits_of(&events), [settled]);
        assert!(completed(&events), "{events:?}");
    }
}

#[test]
fn approving_a_plan_leaves_plan_mode_for_the_mode_the_user_picked() {
    let keep_planning =
        "The user chose to keep planning. Stop and wait for the user to say what to change.";
    for (decision, picked) in [
        (PermissionDecision::AllowOnce, Some("default")),
        (PermissionDecision::ALLOW_ALWAYS, Some("acceptEdits")),
        (PermissionDecision::DENY, None),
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
        let expected = match picked {
            Some(mode) => json!({"behavior":"allow","updatedInput":input,
                "updatedPermissions":[{"type":"setMode","mode":mode,"destination":"session"}]}),
            None => json!({"behavior":"deny","message":keep_planning}),
        };
        assert_eq!(sdk["response"]["response"], expected);
    }
}

#[test]
fn a_follow_up_after_an_approved_plan_runs_in_the_mode_the_user_picked_and_no_wider() {
    let mut runtime = ready();
    feed(&mut runtime, mode("plan"));
    let plan = prompt_command("Plan the fix", "client-1", SessionAccessMode::Plan);
    send(&mut runtime, plan);
    let input = json!({"plan":"1. Fix the bug"});
    feed(
        &mut runtime,
        tool_use("m", "p1", "ExitPlanMode", input.clone()),
    );
    let request = can_use_tool("cli-p", "ExitPlanMode", "p1", input);
    let request_id = card(&feed(&mut runtime, request), "plan card");
    let approval = resolve(&mut runtime, &request_id, PermissionDecision::AllowOnce);
    answered(&mut runtime, approval);
    feed(&mut runtime, mode("default"));
    feed(&mut runtime, finished());

    feed(&mut runtime, mode("acceptEdits"));
    let (events, egress) = ingest(&mut runtime, run_start());
    assert!(absorbed(&events), "{events:?}");
    one_interrupt(&egress);
    feed(&mut runtime, finished());

    feed(&mut runtime, mode("default"));
    assert!(turn_started(&feed(&mut runtime, run_start())));
    assert_eq!(
        runtime.harness_turn_authority(),
        Some(HarnessTurnAuthority::ApprovedChangeFrom("plan"))
    );
    adopt(&mut runtime);
    assert!(completed(&feed(&mut runtime, finished())));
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
        tool_use("m1", "task", "Task", json!({"prompt":"look"})),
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
    let mut result = tool_result("sub-0", false);
    result["parent_tool_use_id"] = json!("task");
    let finished = feed(&mut runtime, result);
    assert!(!absorbed(&finished), "{finished:?}");
    let allow = resolve(&mut runtime, &cards[1], PermissionDecision::AllowOnce);
    answered(&mut runtime, allow);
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
    assert!(sage_acp_core::validate_structure(&result).is_err());
    let discarded = runtime.discard_invalid_response(&result).unwrap();
    assert!(completed(&discarded.into_parts().0));
}

fn subagent_asks(runtime: &mut ClaudeSdkRuntime, key: &str, tool: &str, input: Value) {
    let launch = json!({"description":"Write a file","prompt":"Go","run_in_background":true});
    feed(runtime, tool_use(&format!("m-{key}"), key, "Agent", launch));
    feed(
        runtime,
        json!({"type":"system","subtype":"task_started","task_id":format!("agent-{key}"),"tool_use_id":key}),
    );
    let mut request = can_use_tool(&format!("ask-{key}"), tool, &format!("tool-{key}"), input);
    request["request"]["agent_id"] = json!(format!("agent-{key}"));
    card(&feed(runtime, request), "the subagent's card");
}

fn answered(runtime: &mut ClaudeSdkRuntime, egress: AdapterEgress) -> Value {
    let (sdk, token) = (body(&egress), egress.into_token());
    if token.deny_request().is_some() {
        runtime.commit_mandatory_egress(&token).unwrap();
    }
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime.resolve_egress(token.clone(), resolution).unwrap();
    }
    sdk
}

fn cancelled_cards(events: &[AdapterEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AdapterEvent::PermissionResolved {
                    state: ServerRequestState::Cancelled,
                    ..
                }
            )
        })
        .count()
}

fn adopt(runtime: &mut ClaudeSdkRuntime) -> Vec<AdapterEvent> {
    let client = RequiredText::new("client", "harness-turn").unwrap();
    runtime.adopt_turn(client, &Mapper).unwrap().into_parts().0
}

#[test]
fn a_background_subagent_still_asking_when_the_turn_ends_is_asked_about_again() {
    let mut runtime = prompted();
    subagent_asks(&mut runtime, "one", "Bash", json!({"command":"ls"}));
    let questions = json!({"questions":[{"question":"Which?","header":"Pick","multiSelect":false,
        "options":[{"label":"A","description":""},{"label":"B","description":""}]}]});
    subagent_asks(&mut runtime, "two", "AskUserQuestion", questions);
    feed(
        &mut runtime,
        can_use_tool("main", "Bash", "tool-main", json!({"command":"pwd"})),
    );

    let ended = feed(&mut runtime, finished());
    assert_eq!(
        cancelled_cards(&ended),
        3,
        "the ended turn keeps no open card"
    );
    let [
        ..,
        AdapterEvent::Turn { state, .. },
        AdapterEvent::TurnStarted { .. },
    ] = &ended[..]
    else {
        panic!("a new turn follows the ended one: {ended:?}");
    };
    assert_eq!(*state, TurnState::Completed);

    let asked = adopt(&mut runtime);
    let cards: Vec<_> = asked
        .iter()
        .filter_map(|event| card_of(std::slice::from_ref(event)))
        .collect();
    let [command, question] = &cards[..] else {
        panic!("only the subagents ask again: {asked:?}");
    };
    let allow = resolve(&mut runtime, command, PermissionDecision::AllowOnce);
    let allow = answered(&mut runtime, allow);
    assert_eq!(allow["response"]["request_id"], "ask-one");
    assert_eq!(allow["response"]["response"]["behavior"], "allow");
    let deny = resolve(&mut runtime, question, PermissionDecision::Deny(None));
    assert_eq!(
        answered(&mut runtime, deny)["response"]["request_id"],
        "ask-two"
    );
    let settled = runtime.answers_delivered(&Mapper).unwrap().unwrap();
    assert!(completed(settled.events()), "{:?}", settled.events());
}

fn refusal(replies: &[AdapterEgress]) -> String {
    let [reply] = replies else {
        panic!("exactly one request is refused");
    };
    let response = &body(reply)["response"]["response"];
    assert_eq!(response["behavior"], "deny");
    response["message"].as_str().unwrap().to_owned()
}

#[test]
fn a_subagent_still_asking_after_stop_is_refused_and_opens_no_turn() {
    let mut runtime = prompted();
    let stop = runtime.command(AdapterCommand::Cancel).unwrap();
    deliver(&mut runtime, stop);
    subagent_asks(&mut runtime, "one", "Bash", json!({"command":"ls"}));
    let (events, replies) = ingest(&mut runtime, finished());
    assert!(matches!(
        events.last(),
        Some(AdapterEvent::Turn {
            state: TurnState::Cancelled,
            ..
        })
    ));
    assert!(refusal(&replies).contains("The user stopped the turn"));
}

#[test]
fn a_request_no_turn_can_hold_is_not_reported_as_declined_by_the_user() {
    let mut runtime = prompted();
    subagent_asks(&mut runtime, "one", "Bash", json!({"command":"ls"}));
    assert!(turn_started(&feed(&mut runtime, finished())));
    let refused = refusal(&runtime.decline_turn().unwrap());
    assert!(refused.contains("has not declined"), "{refused}");
}

#[test]
fn a_subagent_that_ends_while_asking_takes_its_card_with_it() {
    let mut runtime = prompted();
    subagent_asks(&mut runtime, "one", "Bash", json!({"command":"ls"}));
    feed(&mut runtime, finished());
    adopt(&mut runtime);
    let ended = feed(
        &mut runtime,
        json!({"type":"system","subtype":"task_notification","task_id":"agent-one",
            "tool_use_id":"one","status":"stopped","summary":"Stopped"}),
    );
    assert_eq!(cancelled_cards(&ended), 1);
    assert!(completed(&ended), "{ended:?}");
}

#[test]
fn claudes_questions_become_a_question_card_and_the_answers_return_as_its_input() {
    use sage_acp_protocol::intent::user_input::UserInputAnswers;
    let mut runtime = prompted();
    feed(
        &mut runtime,
        tool_use("m1", "ask1", "AskUserQuestion", json!({})),
    );
    let input = json!({"questions":[
        {"question":"Which test runner?","header":"Runner","multiSelect":false,
         "options":[{"label":"Vitest","description":"Fast"},{"label":"Jest","description":"Familiar"}]},
        {"question":"Which checks?","header":"Checks","multiSelect":true,
         "options":[{"label":"Lint","description":""},{"label":"Tests","description":""}]}]});
    let request = can_use_tool("cli-q", "AskUserQuestion", "ask1", input.clone());
    let events = feed(&mut runtime, request);
    let Some((
        request_id,
        NormalizedPayload::PermissionRequest {
            user_input: Some(questions),
            ..
        },
    )) = card_with_payload(&events)
    else {
        panic!("the card asks questions: {events:?}");
    };
    let asked = questions.questions.as_slice();
    assert_eq!(asked[0].question.as_str(), "Which test runner?");
    assert!(asked[1].multi_select);
    let answers: UserInputAnswers = serde_json::from_value(json!([
        {"questionId":"q0","selectedOption":"Vitest"},
        {"questionId":"q1","selectedOptions":["Lint","Tests"],"text":"Types"}]))
    .unwrap();
    let decision = PermissionDecision::Answer(answers);
    let sdk = body(&resolve(&mut runtime, &request_id, decision));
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
        tool_use(
            "m1",
            "toolu_task",
            "Agent",
            json!({"description":"Find the tests","prompt":"List the test files","subagent_type":"Explore"}),
        ),
    );
    let shown_as = |events: &[AdapterEvent], state: &str| {
        events.iter().any(|event| {
            matches!(event, AdapterEvent::ChildThreadItem {
                payload: NormalizedPayload::Collaboration { agent_states, receiver_labels, .. },
                child_thread_id,
                ..
            } if child_thread_id.as_str() == "toolu_task"
                && receiver_labels.as_slice()[0].as_str() == "Find the tests"
                && agent_states.as_slice()[0].1.as_str() == state)
        })
    };
    assert!(shown_as(&spawned, "running"), "{spawned:?}");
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
            AdapterEvent::ChildLiveItem { payload: NormalizedPayload::Text { text, .. }, .. }
                if text.as_str() == "Looking")),
        "a finished block shows whole at once: {inner:?}"
    );
    let mut result = tool_result("sub-1", false);
    result["parent_tool_use_id"] = json!("toolu_task");
    let result = feed(&mut runtime, result);
    assert!(result.iter().any(|event| matches!(event,
        AdapterEvent::ChildLiveItem { item_id, lifecycle, .. }
            if item_id.as_str() == "sub-1" && lifecycle.is_terminal())));
    let ended = feed(&mut runtime, tool_result("toolu_task", false));
    assert!(shown_as(&ended, "completed"), "{ended:?}");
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

fn turn_ended(events: &[AdapterEvent]) -> bool {
    events.iter().any(
        |event| matches!(event, AdapterEvent::Turn { state, .. } if *state != TurnState::Running),
    )
}

#[test]
fn a_message_sent_while_claude_works_is_accepted_and_keeps_the_turn_open() {
    let mut runtime = prompted();
    assert!(runtime.capabilities().unwrap().active_turn_steer);
    let steer = AdapterCommand::Steer {
        prompt: Prompt::new("prompt", "Only the first page").unwrap(),
        client_message_id: RequiredText::new("client", "client-2").unwrap(),
    };
    let egress = runtime.command(steer).unwrap();
    let request_id = egress.token().request_id().unwrap();
    let user = deliver(&mut runtime, egress);
    assert_eq!(user["message"]["content"][0]["text"], "Only the first page");
    let uuid = user["uuid"].as_str().unwrap().to_owned();
    let lifecycle = |state: &str, event: &str| json!({"type":"command_lifecycle","command_uuid":uuid,"state":state,"uuid":event});
    let queued = feed(&mut runtime, lifecycle("queued", "e1"));
    assert!(matches!(
        queued[..],
        [AdapterEvent::SteerWaiting { request_id: id }] if id == request_id
    ));
    let first = feed(&mut runtime, finished());
    assert!(!turn_ended(&first), "the waiting message runs in this turn");
    feed(&mut runtime, lifecycle("started", "e2"));
    assert!(completed(&feed(&mut runtime, finished())));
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
fn a_dense_tool_result_is_shown_shortened_and_other_broken_frames_fail() {
    use sage_acp_core::StructuralError;
    let mut runtime = prompted();
    feed(&mut runtime, tool_use("m", "dense", "mcp_fetch", json!({})));
    let mut result = tool_result("dense", false);
    result["message"]["content"][0]["content"] =
        json!({"tree":vec![json!({"path":"src/f.rs"}); 700]});
    let result = frame(result);
    let invalid = runtime.validate_ingress(&result);
    assert_eq!(invalid, Err(StructuralError::ArrayTooLarge));
    let recovered = runtime
        .recover_structural_frame(&result, StructuralError::ArrayTooLarge, &Mapper)
        .unwrap();
    let item = |event: &AdapterEvent| matches!(event, AdapterEvent::Item { .. });
    assert!(
        recovered.events().iter().any(item),
        "{:?}",
        recovered.events()
    );
    let failed = runtime.recover_structural_frame(&result, StructuralError::DuplicateKey, &Mapper);
    assert!(failed.is_err());
}

#[test]
fn a_resume_claude_answers_with_no_such_conversation_reports_a_missing_session() {
    let mut runtime = runtime();
    send(&mut runtime, AdapterCommand::Initialize);
    let missing = frame(
        json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "num_turns":0,"session_id":"session-claude-sdk","usage":{},
        "errors":["No conversation found with session ID: 11111111-2222-4333-8444-555555555555"]}),
    );
    assert!(matches!(
        runtime.ingest(&missing, &Mapper),
        Err(AdapterRuntimeError::SessionNotFound)
    ));
}
