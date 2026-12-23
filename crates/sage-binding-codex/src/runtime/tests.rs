#[cfg(windows)]
use crate::test_identity::version_line;
use crate::test_identity::{MANAGED_CODEX_HOME, user_agent};
use serde_json::{Value, json};

use super::*;
#[cfg(windows)]
use crate::CodexProjectRootAuthority;
use crate::Platform;
use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, Frame, HarnessAdapter,
    IncrementalFrameDecoder, Prompt, test_support::FixedMapper, test_support::json_frame,
    test_support::prompt_command,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
#[cfg(windows)]
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::TurnState,
    permissions::PermissionDecision,
};
#[cfg(windows)]
use sage_project::ProjectRootAuthority;
#[cfg(windows)]
use sage_test_support::temp_dir::TestTempDir;

mod foreign_thread_tests;

const MAPPER: FixedMapper = FixedMapper::new(r"C:\repo\src\lib.rs", "root-runtime", "src/lib.rs");

trait Feed {
    fn feed(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError>;

    #[track_caller]
    fn feed_ok(&mut self, value: Value) -> AdapterBatch {
        self.feed(value).unwrap()
    }

    #[track_caller]
    fn feed_expect(&mut self, value: Value, message: &str) -> AdapterBatch {
        self.feed(value).expect(message)
    }
}

impl<T: HarnessAdapter> Feed for T {
    fn feed(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest(&frame(value), &MAPPER)
    }
}

fn frame(value: Value) -> Frame {
    json_frame(&value)
}

fn prompt(text: &str, client_message_id: &str) -> AdapterCommand {
    prompt_command(text, client_message_id, SessionAccessMode::ReadOnly)
}

fn model_id(model: Option<&str>) -> Option<sage_acp_protocol::intent::ModelId> {
    model.map(|model| RequiredText::new("modelId", model).unwrap())
}

fn new_session(model: Option<&str>) -> AdapterCommand {
    AdapterCommand::NewSession {
        native_root: r"C:\repo".into(),
        model: model_id(model),
    }
}

fn fixture_runtime() -> CodexRuntime {
    CodexRuntime::fixture(Platform::WindowsX86_64)
}

#[cfg(windows)]
fn observed_cli(label: &str) -> (TestTempDir, std::path::PathBuf) {
    let directory = TestTempDir::new(label);
    let package = directory.join("node_modules/@openai/codex");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("package.json"), br#"{"name":"@openai/codex"}"#).unwrap();
    let path = directory.join("codex.cmd");
    std::fs::write(&path, "@echo off\r\n").unwrap();
    (directory, path)
}

#[cfg(windows)]
fn launch_project_id() -> SageProjectId {
    SageProjectId::parse("project-codex-launch").unwrap()
}

#[cfg(windows)]
fn launch_root_id() -> SageRootId {
    SageRootId::parse("root-codex-launch").unwrap()
}

#[cfg(windows)]
fn launch_root() -> CodexProjectRootAuthority {
    CodexProjectRootAuthority::for_test(
        ProjectRootAuthority::for_test(
            launch_project_id(),
            ProjectGeneration::ZERO,
            launch_root_id(),
            &std::env::current_dir().unwrap(),
        )
        .unwrap(),
    )
}

#[cfg(windows)]
fn admitted_runtime(
    binding: std::sync::Arc<crate::AdmittedCodexBinding>,
    epoch: u64,
    session: &str,
) -> Result<CodexRuntime, AdapterRuntimeError> {
    CodexRuntime::from_admitted_binding(
        binding,
        launch_root(),
        RuntimeEpoch::new(epoch).expect("epoch"),
        SageAgentSessionId::parse(session).expect("session"),
    )
}

fn request_id(egress: &AdapterEgress) -> u64 {
    serde_json::from_slice::<Value>(egress.frame().payload()).expect("outbound json")["id"]
        .as_u64()
        .expect("request id")
}

fn initialize(runtime: &mut CodexRuntime) {
    let egress = runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize");
    let id = request_id(&egress);
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Queued)
        .expect("queued");
    let batch = runtime.feed_expect(
        json!({"id":id,"result":{
            "userAgent":user_agent("sage", "unknown"),
            "codexHome":MANAGED_CODEX_HOME,
            "platformFamily":"windows",
            "platformOs":"windows"
        }}),
        "initialize response",
    );
    assert!(matches!(batch.events(), [AdapterEvent::Initialized { .. }]));
    assert_eq!(batch.egress().len(), 1);
    assert!(!batch.egress()[0].token().is_mandatory());
    runtime
        .resolve_egress(batch.egress()[0].token().clone(), EgressResolution::Queued)
        .expect("initialized notification queued");
}

fn ready(runtime: &mut CodexRuntime) {
    ready_with_reported_config(runtime, None, None);
}

fn ready_with_reported_config(
    runtime: &mut CodexRuntime,
    model: Option<&str>,
    effort: Option<&str>,
) {
    initialize(runtime);
    let egress = runtime.command(new_session(None)).expect("new session");
    let id = request_id(&egress);
    runtime.feed_expect(
        json!({"id":id,"result":{"thread":{"id":"thread-1"},"model":model,"reasoningEffort":effort}}),
        "session response",
    );
}

fn ignored_late(batch: &AdapterBatch) -> bool {
    matches!(batch.events(), [AdapterEvent::IgnoredLate])
}

fn turn_is(batch: &AdapterBatch, expected: TurnState) -> bool {
    matches!(batch.events(), [AdapterEvent::Turn { state, .. }] if *state == expected)
}

fn turn_failed(batch: &AdapterBatch) -> bool {
    matches!(
        batch.events(),
        [
            AdapterEvent::Error(_),
            AdapterEvent::Turn {
                state: TurnState::Failed,
                ..
            }
        ]
    )
}

fn running_turn(runtime: &mut CodexRuntime) {
    let egress = runtime
        .command(prompt("Inspect only", "client-1"))
        .expect("prompt");
    let id = request_id(&egress);
    runtime.feed_expect(
        json!({"id":id,"result":{"turn":{"id":"turn-1"}}}),
        "prompt response",
    );
    runtime.feed_expect(
        json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1"}}}),
        "turn start",
    );
}

fn turn_started_on(thread: &str, turn: &str) -> Value {
    json!({"method":"turn/started","params":{
        "threadId":thread,"turn":{"id":turn,"status":"inProgress"}
    }})
}

fn turn_started(turn: &str) -> Value {
    turn_started_on("thread-1", turn)
}

fn turn_completed(turn: &str, status: &str) -> Value {
    json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":turn,"status":status}
    }})
}

#[cfg(windows)]
fn steer(text: &str, client_message_id: &str) -> AdapterCommand {
    AdapterCommand::Steer {
        prompt: Prompt::new("prompt", text).unwrap(),
        client_message_id: RequiredText::new("client", client_message_id).unwrap(),
    }
}

#[cfg(windows)]
fn observed_binding(label: &str, program: &str) -> (TestTempDir, crate::AdmittedCodexBinding) {
    let (directory, path) = observed_cli(label);
    let binding =
        crate::AdmittedCodexBinding::admit_observed_for_test(path, version_line(program)).unwrap();
    (directory, binding)
}

#[cfg(windows)]
fn observed_initialize_response(id: u64) -> Value {
    json!({"id":id,"result":{
        "userAgent":user_agent("Codex Desktop", "dumb"),
        "codexHome":r"C:\Users\test\.codex",
        "platformFamily":"windows","platformOs":"windows"
    }})
}

#[cfg(windows)]
fn initialize_observed(runtime: &mut CodexRuntime) -> Result<AdapterBatch, AdapterRuntimeError> {
    let egress = runtime.command(AdapterCommand::Initialize).unwrap();
    let id = request_id(&egress);
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Queued)
        .unwrap();
    runtime.feed(observed_initialize_response(id))
}

#[test]
#[cfg(windows)]
fn steer_targets_only_the_active_codex_turn() {
    let (_cli, binding) = observed_binding("sage-observed-codex-steer", "codex-cli");
    let binding = std::sync::Arc::new(binding);
    let mut runtime = admitted_runtime(binding, 24, "session-observed-steer").unwrap();
    let initialized = initialize_observed(&mut runtime).unwrap();
    let [AdapterEvent::Initialized { capabilities }] = initialized.events() else {
        panic!("observed initialize publishes capabilities");
    };
    assert!(capabilities.active_turn_steer);
    let token = initialized.egress()[0].token().clone();
    runtime
        .resolve_egress(token, EgressResolution::Queued)
        .unwrap();
    let start_egress = runtime.command(new_session(None)).unwrap();
    let start_req: Value = serde_json::from_slice(start_egress.frame().payload()).unwrap();
    assert_eq!(start_req["method"], "thread/start");
    assert_eq!(
        start_req["params"]["config"]["tools.update_plan.enabled"],
        json!(true),
        "R8/L-S4: Codex thread/start must enable tools.update_plan.enabled"
    );
    let start_id = request_id(&start_egress);
    runtime.feed_ok(json!({"id": start_id, "result": {"thread":{"id":"thread-1"}}}));
    running_turn(&mut runtime);
    let steer_request = runtime
        .command(steer("Change direction", "steer-1"))
        .expect("active turn steer");
    assert_eq!(
        serde_json::from_slice::<Value>(steer_request.frame().payload()).unwrap(),
        json!({"id":request_id(&steer_request),"method":"turn/steer","params":{
            "threadId":"thread-1","expectedTurnId":"turn-1",
            "clientUserMessageId":"steer-1",
            "input":[{"type":"text","text":"Change direction"}]
        }})
    );
    let accepted = runtime.feed_expect(
        json!({"id":request_id(&steer_request),"result":{"turnId":"turn-1"}}),
        "steer response",
    );
    assert!(matches!(
        accepted.events(),
        [AdapterEvent::SteerResponse { request_id: id, accepted: true }]
            if *id == request_id(&steer_request)
    ));
    let rejected = runtime
        .command(steer("Rejected direction", "steer-rejected"))
        .expect("second steer request");
    let refusal = runtime.feed_expect(
        json!({"id":request_id(&rejected),"error":{"code":-32602,"message":"stale turn"}}),
        "asynchronous steer rejection",
    );
    assert!(refusal.events().iter().any(|event| matches!(
        event,
        AdapterEvent::SteerResponse { request_id: id, accepted: false }
            if *id == request_id(&rejected)
    )));
    runtime.feed_ok(turn_completed("turn-1", "completed"));
    assert!(runtime.command(steer("Too late", "steer-2")).is_err());
}

#[test]
fn prompt_and_interrupt_rpc_errors_emit_terminal_failure_without_replay() {
    let mut prompt_failed = fixture_runtime();
    ready(&mut prompt_failed);
    let turn = prompt_failed
        .command(prompt("Never replay", "failed-prompt"))
        .unwrap();
    let prompt_id = request_id(&turn);
    let failed = prompt_failed.feed_ok(json!({"id":prompt_id,"error":{"message":"rejected"}}));
    assert!(turn_failed(&failed));
    assert!(prompt_failed.command(AdapterCommand::Cancel).is_err());

    let mut interrupt_failed = fixture_runtime();
    ready(&mut interrupt_failed);
    running_turn(&mut interrupt_failed);
    let cancel = interrupt_failed.command(AdapterCommand::Cancel).unwrap();
    let cancel_id = request_id(&cancel);
    let failed =
        interrupt_failed.feed_ok(json!({"id":cancel_id,"error":{"message":"interrupt failed"}}));
    assert!(turn_failed(&failed));
}

#[cfg(windows)]
#[test]
fn admitted_binding_is_the_only_constructor_that_crosses_the_launch_gate() {
    let registration = crate::CodexBindingRegistration::admitted_for_test();
    let binding = registration.refresh().unwrap();
    assert!(admitted_runtime(binding, 1, "session-admitted").is_ok());
}

#[cfg(windows)]
#[test]
fn runtime_retains_admission_authority_and_frozen_environment_until_teardown() {
    let registration = crate::CodexBindingRegistration::admitted_for_test();
    let binding = registration.refresh().unwrap();
    let expected_environment = binding.launch_environment().to_vec();
    let retained = std::sync::Arc::downgrade(&binding);
    let runtime = admitted_runtime(binding, 1, "session-retained-authority").unwrap();

    drop(registration);
    assert!(retained.upgrade().is_some());
    assert_eq!(runtime.launch_environment().unwrap(), expected_environment);
    drop(runtime);
    assert!(retained.upgrade().is_none());
}

#[cfg(windows)]
#[test]
fn admitted_runtime_builds_the_exact_contained_app_server_launch_contract() {
    use std::ffi::OsStr;

    use sage_acp_core::RequiredContainment;

    let registration = crate::CodexBindingRegistration::admitted_for_test();
    let binding = registration.refresh().unwrap();
    let expected_entrypoint = binding.entrypoint().path.clone();
    let expected_sha256 = binding.entrypoint().sha256;
    let expected_bytes = binding.entrypoint().byte_len;
    let expected_environment = binding.launch_environment().to_vec();
    let working_directory = std::env::current_dir().unwrap().canonicalize().unwrap();
    let mut runtime = admitted_runtime(binding, 23, "session-launch-contract").unwrap();

    let spec = runtime.launch_spec().expect("admitted launch contract");

    assert_eq!(spec.runtime_epoch, 23);
    assert!(!spec.binding_id.is_nil());
    assert!(!spec.artifact.artifact_id.is_nil());
    assert_ne!(spec.binding_id, spec.artifact.artifact_id);
    assert_eq!(spec.artifact.canonical_absolute_path, expected_entrypoint);
    assert_eq!(spec.artifact.sha256, expected_sha256);
    assert_eq!(spec.artifact.byte_len, expected_bytes);
    assert_eq!(spec.fixed_args.as_slice(), [OsStr::new("app-server")]);
    let environment = spec.environment.as_slice();
    let lossy = |value: &std::ffi::OsString| value.to_string_lossy().into_owned();
    let pairs: Vec<_> = environment
        .iter()
        .map(|(key, value)| (lossy(key), lossy(value)))
        .collect();
    assert_eq!(pairs, expected_environment);
    let keys: Vec<_> = environment.iter().map(|(key, _)| lossy(key)).collect();
    assert_eq!(
        keys,
        [
            "PATH",
            "APPDATA",
            "ComSpec",
            "PATHEXT",
            "SystemRoot",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "WINDIR",
        ]
    );
    let path = environment
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(OsStr::new("PATH")))
        .map(|(_, value)| value)
        .expect("the npm Codex launcher needs an explicit node PATH");
    assert!(
        std::path::Path::new(path).join("node.exe").is_file(),
        "the isolated environment admits the node runtime resolved from the launcher"
    );
    for inherited in ["HOME", "OPENAI_API_KEY"] {
        let inherited = OsStr::new(inherited);
        assert!(
            environment
                .iter()
                .all(|(key, _)| !key.eq_ignore_ascii_case(inherited))
        );
    }
    assert_eq!(spec.project_root.as_path(), working_directory);
    assert_eq!(spec.required_guarantee, RequiredContainment::EnforcedTree);
    let limits = &spec.limits;
    assert_eq!(
        limits.active_processes,
        limits.descendants.saturating_add(1)
    );
}

#[cfg(windows)]
#[test]
fn retained_launch_authority_fails_closed_after_binding_drift() {
    let registration = crate::CodexBindingRegistration::admitted_for_test();
    let binding = registration.refresh().unwrap();
    let mut runtime = admitted_runtime(binding, 25, "session-launch-drift").unwrap();

    registration.induce_drift_for_test();
    let unavailable = Some(AdapterRuntimeError::LaunchUnavailable);
    assert_eq!(runtime.launch_spec().err(), unavailable);
    let drift = Some(crate::CodexAdmissionUnavailable::Drift);
    assert_eq!(registration.refresh().err(), drift);
    assert!(!registration.is_available());
}

fn command_item(
    method: &str,
    thread: &str,
    turn: &str,
    id: &str,
    status: &str,
    extra: Value,
) -> Value {
    let mut value = json!({"method":method,"params":{
        "threadId":thread,"turnId":turn,"item":{"id":id,"type":"commandExecution","status":status}
    }});
    if let Value::Object(extra) = extra {
        value["params"]["item"]
            .as_object_mut()
            .unwrap()
            .extend(extra);
    }
    value
}

fn started_command(id: &str, extra: Value) -> Value {
    command_item(
        "item/started",
        "thread-1",
        "turn-1",
        id,
        "inProgress",
        extra,
    )
}

#[test]
fn initialize_session_prompt_stream_tool_usage_cancel_and_terminal_are_normalized() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    assert!(runtime.capabilities().expect("capabilities").prompt);
    running_turn(&mut runtime);

    let text = runtime.feed_expect(
        json!({"method":"item/agentMessage/delta","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":"message-1",
            "delta":"read C:\\Users\\private\\token with Bearer secret-value"
        }}),
        "text delta",
    );
    let AdapterEvent::Item { payload, .. } = &text.events()[0] else {
        panic!("item event")
    };
    let encoded = serde_json::to_string(payload).expect("safe payload");
    assert!(encoded.contains(r"read C:\\Users\\private\\token with"));
    assert!(!encoded.contains("secret-value"));

    let tool = runtime.feed_expect(
        command_item(
            "item/completed",
            "thread-1",
            "turn-1",
            "tool-1",
            "completed",
            json!({"command":"do not expose this"}),
        ),
        "tool terminal",
    );
    assert!(matches!(
        tool.events(),
        [AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall { .. },
            ..
        }]
    ));

    let usage = runtime.feed_expect(
        json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":"thread-1","turnId":"turn-1",
            "tokenUsage":{"last":{"inputTokens":8,"outputTokens":3}}
        }}),
        "usage",
    );
    let [AdapterEvent::Usage { turn_id, payload }] = usage.events() else {
        panic!("usage event")
    };
    let native_turn = turn_id.turn_id.as_ref().map(ExternalId::as_str);
    assert_eq!(native_turn, Some("turn-1"));
    assert!(turn_id.turn_client_message_id.is_some());
    let expected = NormalizedPayload::Usage {
        input_tokens: 8,
        output_tokens: 3,
        context_window: None,
    };
    assert_eq!(payload, &expected);

    let cancel = runtime.command(AdapterCommand::Cancel).expect("cancel");
    assert!(cancel.token().is_control() && cancel.token().is_cancel());
    let cancel_id = request_id(&cancel);
    let wire: Value = serde_json::from_slice(cancel.frame().payload()).expect("cancel json");
    assert_eq!(wire["method"], "turn/interrupt");
    let acknowledged = runtime.feed_expect(json!({"id":cancel_id,"result":{}}), "cancel response");
    assert!(matches!(
        acknowledged.events(),
        [AdapterEvent::Acknowledged]
    ));
    let terminal = runtime.feed_expect(turn_completed("turn-1", "interrupted"), "terminal");
    assert!(
        matches!(
            terminal.events(),
            [
                ..,
                AdapterEvent::Turn {
                    state: TurnState::Cancelled,
                    ..
                }
            ]
        ),
        "Sage asked for this stop, so it is a user cancel"
    );
}

#[test]
fn command_snapshots_reject_foreign_or_retired_turns_without_borrowing_prior_content() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    runtime.feed_expect(
        started_command("command-1", json!({"aggregatedOutput":"turn one only"})),
        "first command",
    );
    let foreign = command_item(
        "item/started",
        "foreign-thread",
        "turn-1",
        "command-1",
        "inProgress",
        json!({}),
    );
    assert!(matches!(
        runtime.feed(foreign),
        Err(AdapterRuntimeError::Operation)
    ));
    runtime.feed_expect(turn_completed("turn-1", "completed"), "first terminal");
    let old = runtime.feed_expect(
        started_command("command-1", json!({})),
        "old turn is ignored",
    );
    assert!(ignored_late(&old));

    let next = runtime
        .command(prompt("Start a separate turn", "client-2"))
        .expect("next turn");
    let next_id = request_id(&next);
    runtime.feed_expect(
        json!({"id":next_id,"result":{"turn":{"id":"turn-2"}}}),
        "next turn response",
    );
    let next_item = runtime.feed_expect(
        command_item(
            "item/started",
            "thread-1",
            "turn-2",
            "command-1",
            "inProgress",
            json!({}),
        ),
        "new-turn command",
    );
    assert!(matches!(
        next_item.events(),
        [AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall { locations, .. },
            ..
        }] if locations.as_slice().is_empty()
    ));
}

fn delta_event(method: &str, item: &str, delta: &str) -> Value {
    json!({"method":method,"params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":item,"delta":delta
    }})
}

fn message_delta(item: &str, delta: &str) -> Value {
    delta_event("item/agentMessage/delta", item, delta)
}

fn streamed_views(runtime: &mut CodexRuntime, item: &str, deltas: &[&str]) -> Vec<String> {
    deltas
        .iter()
        .copied()
        .chain(["\n"])
        .map(|delta| {
            let batch = runtime.feed_expect(message_delta(item, delta), "delta");
            let AdapterEvent::Item {
                payload: NormalizedPayload::Text { text, .. },
                ..
            } = &batch.events()[0]
            else {
                panic!("text snapshot")
            };
            text.as_str().to_owned()
        })
        .collect()
}

#[test]
fn a_reply_that_redaction_makes_longer_than_an_item_is_clipped_at_turn_end() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let delta = "token=abc ".repeat(2_500);
    for _ in 0..10 {
        runtime.feed_expect(message_delta("reply", &delta), "delta");
    }
    let batch = runtime.feed_expect(
        turn_completed("turn-1", "completed"),
        "a reply grown by redaction still ends its turn",
    );
    assert!(
        matches!(
            batch.events(),
            [AdapterEvent::Item { payload: NormalizedPayload::Text { text, .. }, .. }, AdapterEvent::Turn { .. }, ..]
                if text.as_str().ends_with('\u{2026}')
                    && text.as_str().len() <= sage_core::limits::LIMITS.wire.normalized_item_bytes as usize
        ),
        "{:?}",
        batch.events().len()
    );
}

#[test]
fn streamed_replies_show_the_home_folder_as_tilde_however_deltas_split_it() {
    let home = std::env::home_dir().expect("home folder");
    let home = home.to_str().expect("UTF-8 home folder");
    let separator = if home.contains('\\') { '\\' } else { '/' };
    let config = format!("{home}{separator}.config");
    let quoted_home = format!("\"{home}");
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let split = home.len() / 2;
    let tilde_config = format!("~{separator}.config");
    let (sibling_tail, spaced_tail) = (format!("{separator}x"), format!("{separator}x\""));
    for (item, deltas, expected) in [
        ("whole", vec![config.as_str()], tilde_config.clone()),
        (
            "split",
            vec![&config[..split], &config[split..]],
            tilde_config,
        ),
        (
            "sibling",
            vec![home, "2", &sibling_tail],
            format!("{home}2{separator}x"),
        ),
        (
            "spaced-sibling",
            vec![quoted_home.as_str(), " Smith", &spaced_tail],
            format!("\"{home} Smith{separator}x\""),
        ),
        (
            "credentials",
            vec!["/srv/alice:hun", "ter2@db/x done"],
            "[redacted] done".to_owned(),
        ),
    ] {
        let views = streamed_views(&mut runtime, item, &deltas);
        assert_eq!(views.last().unwrap(), &format!("{expected}\n"), "{item}");
        for view in &views {
            assert!(!view.contains("hun"), "{item}: {view}");
        }
    }
}

fn active_runtime() -> CodexRuntime {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    runtime
}

fn approval(id: Value, method: &str, item: &str, extra: Value) -> Value {
    let mut request = json!({"id":id,"method":method,"params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":item
    }});
    if let Value::Object(extra) = extra {
        request["params"].as_object_mut().unwrap().extend(extra);
    }
    request
}

fn command_approval(id: &str, item: &str, extra: Value) -> Value {
    approval(
        json!(id),
        "item/commandExecution/requestApproval",
        item,
        extra,
    )
}

fn resolve(request_id: &str, decision: PermissionDecision) -> AdapterCommand {
    AdapterCommand::ResolvePermission {
        request_id: sage_acp_protocol::contract::SageServerRequestId::parse(request_id).unwrap(),
        decision,
    }
}

fn reply_json(egress: &AdapterEgress, message: &str) -> Value {
    serde_json::from_slice(egress.frame().payload()).expect(message)
}

fn offered_kinds(batch: &AdapterBatch) -> Vec<sage_acp_protocol::intent::PermissionOptionKind> {
    let AdapterEvent::PermissionRequest {
        payload:
            NormalizedPayload::PermissionRequest {
                offered_option_kinds: Some(kinds),
                ..
            },
        ..
    } = &batch.events()[0]
    else {
        panic!("permission options")
    };
    kinds.as_slice().to_vec()
}

fn turn_spend(batch: &AdapterBatch, message: &str) -> (u64, u64, u64) {
    batch
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::TurnSpend {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                ..
            } => Some((*input_tokens, *output_tokens, *cache_read_tokens)),
            _ => None,
        })
        .expect(message)
}

#[test]
fn permission_request_waits_for_a_later_deny_and_never_emits_ingress_egress() {
    let mut runtime = active_runtime();
    let request = frame(command_approval(
        "approval-1",
        "tool-1",
        json!({"command":"secret mutation","cwd":"C:\\Users\\private"}),
    ));
    let batch = runtime.ingest(&request, &MAPPER).expect("permission");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::PermissionRequest { .. }]
    ));
    let [
        AdapterEvent::PermissionRequest {
            item_id,
            external_request_id,
            payload: NormalizedPayload::PermissionRequest { summary, .. },
            ..
        },
    ] = batch.events()
    else {
        panic!("permission request");
    };
    assert_eq!(item_id.external_id.as_str(), "tool-1");
    assert_eq!(external_request_id.as_str(), "string:approval-1");
    assert_eq!(summary.as_str(), "Run a command");
    assert!(batch.egress().is_empty());
    assert!(batch.actual_bytes() <= 262_144);

    let egress = runtime
        .command(resolve("string:approval-1", PermissionDecision::DENY))
        .expect("later deny");
    assert!(egress.token().is_mandatory());
    let deny = reply_json(&egress, "deny json");
    assert_eq!(deny["result"]["decision"], "decline");
    assert!(batch.actual_bytes() <= 262_144);
    let token = egress.token().clone();
    runtime
        .commit_mandatory_egress(&token)
        .expect("durable deny");
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("deny queued");
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .expect("deny written");

    let duplicate = runtime.ingest(&request, &MAPPER).expect("duplicate");
    assert!(matches!(
        duplicate.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    assert_eq!(duplicate.egress().len(), 1);
    assert!(duplicate.egress()[0].token().is_mandatory());

    let mut rejected = active_runtime();
    let _batch = rejected.ingest(&request, &MAPPER).expect("permission");
    let egress = rejected
        .command(resolve("string:approval-1", PermissionDecision::DENY))
        .expect("later deny");
    assert_eq!(
        rejected.resolve_egress(egress.token().clone(), EgressResolution::QueueRejected),
        Err(AdapterRuntimeError::MandatoryDenyTeardown)
    );
}

#[test]
fn allow_once_on_codex_does_not_emit_denial_and_records_resolved_allowed() {
    let mut runtime = active_runtime();
    let request = frame(command_approval("approval-allow", "tool-allow", json!({})));
    let first = runtime.ingest(&request, &MAPPER).expect("permission");
    assert!(first.egress().is_empty());

    let allow = runtime
        .command(resolve(
            "string:approval-allow",
            PermissionDecision::AllowOnce,
        ))
        .expect("later allow");
    assert!(!allow.token().is_mandatory());
    runtime
        .resolve_egress(allow.token().clone(), EgressResolution::Queued)
        .expect("allow queued");
    let queued_duplicate = runtime.ingest(&request, &MAPPER).expect("queued duplicate");
    assert!(queued_duplicate.egress().is_empty());

    runtime
        .resolve_egress(allow.into_token(), EgressResolution::Written)
        .expect("allow written");
    let resolved_duplicate = runtime
        .ingest(&request, &MAPPER)
        .expect("resolved duplicate");
    assert!(resolved_duplicate.egress().is_empty());
}

#[test]
fn codex_unknown_command_decisions_offer_reject_only() {
    use sage_acp_protocol::intent::PermissionOptionKind;
    let mut runtime = active_runtime();
    let batch = runtime.feed_expect(
        command_approval(
            "unknown-command",
            "unknown-tool",
            json!({"availableDecisions":["futureDecision",42]}),
        ),
        "unknown decisions permission",
    );
    assert_eq!(offered_kinds(&batch), [PermissionOptionKind::RejectOnce]);
}

#[test]
fn durable_permission_id_correlates_to_codex_jsonrpc_request_id() {
    let mut runtime = active_runtime();
    let batch = runtime.feed_expect(
        command_approval("approval-correlation", "tool-correlation", json!({})),
        "permission",
    );
    let AdapterEvent::PermissionRequest {
        external_request_id,
        ..
    } = &batch.events()[0]
    else {
        panic!("permission request")
    };
    assert_eq!(external_request_id.as_str(), "string:approval-correlation");
}

#[test]
fn codex_permissions_approval_grants_requested_profile_and_emits_turn_spend_deltas() {
    let mut runtime = active_runtime();
    let requested = json!({
        "network": { "enabled": true },
        "fileSystem": { "write": ["C:\\fixture"] }
    });
    let batch = runtime.feed_expect(
        approval(
            json!("approval-requested-profile"),
            "item/permissions/requestApproval",
            "tool-perm-profile",
            json!({"permissions": requested}),
        ),
        "permission",
    );
    assert!(matches!(
        &batch.events()[0],
        AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest { summary, .. },
            ..
        } if summary.as_str().contains("network") && summary.as_str().contains("filesystem write")
    ));
    let allow = runtime
        .command(resolve(
            "string:approval-requested-profile",
            PermissionDecision::AllowOnce,
        ))
        .expect("allow requested permissions");
    let result = &reply_json(&allow, "allow json")["result"];
    assert_eq!(result, &json!({"permissions": requested}));

    let usage = |last: Value, total: Value| {
        json!({"method": "thread/tokenUsage/updated", "params": {
            "threadId": "thread-1", "turnId": "turn-1",
            "tokenUsage": {"last": last, "total": total, "modelContextWindow": 200000}
        }})
    };
    let step1 = runtime.feed_expect(
        usage(
            json!({ "inputTokens": 1000, "cachedInputTokens": 600, "outputTokens": 100 }),
            json!({ "inputTokens": 1000, "cachedInputTokens": 600, "outputTokens": 100 }),
        ),
        "step1 usage",
    );
    assert_eq!(turn_spend(&step1, "step1 spend"), (400, 100, 600));
    let step2 = runtime.feed_expect(
        usage(
            json!({ "inputTokens": 1200, "cachedInputTokens": 900, "outputTokens": 150 }),
            json!({ "inputTokens": 2200, "cachedInputTokens": 1500, "outputTokens": 250 }),
        ),
        "step2 usage",
    );
    assert_eq!(turn_spend(&step2, "step2 spend"), (700, 250, 1500));
}

#[test]
fn malformed_unknown_capacity_plus_one_and_egress_rollback_are_deterministic() {
    let mut runtime = fixture_runtime();
    assert!(matches!(
        runtime.feed(json!("not-an-object")),
        Err(AdapterRuntimeError::Frame)
    ));
    let unknown = runtime.feed_expect(
        json!({"method":"future/event","params":{}}),
        "unknown event",
    );
    assert!(ignored_late(&unknown));

    initialize(&mut runtime);
    for _ in 0..16 {
        runtime
            .command(AdapterCommand::ModelPage { cursor: None })
            .expect("bounded request");
    }
    assert!(matches!(
        runtime.command(AdapterCommand::ModelPage { cursor: None }),
        Err(AdapterRuntimeError::Operation)
    ));

    let mut rollback = fixture_runtime();
    ready(&mut rollback);
    let first = rollback
        .command(prompt("first", "client-first"))
        .expect("first prompt");
    rollback
        .resolve_egress(first.into_token(), EgressResolution::QueueRejected)
        .expect("rollback");
    assert!(rollback.command(prompt("second", "client-second")).is_ok());

    let mut zero_write = fixture_runtime();
    ready(&mut zero_write);
    let first = zero_write
        .command(prompt("first", "client-zero"))
        .expect("first prompt");
    let token = first.token().clone();
    zero_write
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queue admitted");
    zero_write
        .resolve_egress(token, EgressResolution::WriteZeroBytes)
        .expect("definite zero-byte write rollback");
    assert!(zero_write.command(prompt("retry", "client-retry")).is_ok());

    let mut uncertain = fixture_runtime();
    ready(&mut uncertain);
    let first = uncertain
        .command(prompt("possibly written", "client-unknown"))
        .expect("first prompt");
    uncertain
        .resolve_egress(first.into_token(), EgressResolution::DeliveryUnknown)
        .expect("unknown delivery stays reserved");
    assert!(matches!(
        uncertain.command(prompt("must not replay", "client-no-replay")),
        Err(AdapterRuntimeError::Operation)
    ));
}

mod cancel_contract_tests;

#[test]
fn pump_tolerates_dense_and_oversized_codex_notifications_and_classifies_oversized_requests() {
    use sage_acp_core::{EnvelopeId, EnvelopeKind, StructuralError};

    let mut runtime = fixture_runtime();
    ready(&mut runtime);

    let prompt_req = runtime
        .command(prompt_command(
            "list files",
            "client-dense",
            SessionAccessMode::WorkspaceWrite,
        ))
        .unwrap();
    let prompt_id = request_id(&prompt_req);
    runtime
        .resolve_egress(prompt_req.into_token(), EgressResolution::Written)
        .unwrap();
    runtime.feed_ok(
        json!({"id": prompt_id, "result": {"turn": {"id": "turn-1", "status": "inProgress"}}}),
    );
    runtime.feed_ok(turn_started("turn-1"));

    let dense_mcp = frame(json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{
            "type":"mcpToolCall","id":"mcp-dense","server":"mcp_apps","tool":"git.fetch_tree",
            "status":"completed","arguments":{},"result":{"structuredContent":{"tree": vec![json!({"path":"a.rs"}); 700]}}
        }
    }}));
    assert_eq!(
        runtime.validate_ingress(&dense_mcp),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_mcp, StructuralError::ArrayTooLarge, &MAPPER)
        .expect("dense parent MCP notification recovers");
    assert!(matches!(recovered.events(), [AdapterEvent::Item { .. }]));

    let mut decoder = IncrementalFrameDecoder::with_envelope_spec(runtime.envelope_spec());
    let big_blob = "x".repeat(sage_core::limits::LIMITS.wire.frame_bytes as usize + 4_096);
    let big_line = format!(
        "{{\"method\":\"rawResponseItem/completed\",\"params\":{{\"threadId\":\"thread-1\",\"blob\":\"{big_blob}\"}}}}\n"
    );
    for chunk in big_line.as_bytes().chunks(8_192) {
        assert!(decoder.push_chunk(chunk).unwrap().is_none());
    }
    let notif = decoder
        .take_unadmittable()
        .expect("oversized notification classified");
    assert_eq!(notif.kind, EnvelopeKind::Notification);
    let _ = runtime
        .oversize_notification(notif.method, notif.bytes)
        .unwrap();

    let mut req_decoder = IncrementalFrameDecoder::with_envelope_spec(runtime.envelope_spec());
    let big_req = format!(
        "{{\"id\":88,\"method\":\"item/commandExecution/requestApproval\",\"params\":{{\"threadId\":\"thread-1\",\"blob\":\"{big_blob}\"}}}}\n"
    );
    for chunk in big_req.as_bytes().chunks(8_192) {
        assert!(req_decoder.push_chunk(chunk).unwrap().is_none());
    }
    let req_env = req_decoder
        .take_unadmittable()
        .expect("oversized request classified");
    assert_eq!(req_env.kind, EnvelopeKind::Request);
    assert_eq!(req_env.id, Some(EnvelopeId::Num(88)));
    let reply_batch = runtime
        .accept_oversized_request(&req_env)
        .unwrap()
        .expect("bounded JSON-RPC error reply");
    assert_eq!(reply_batch.egress().len(), 1);

    let done = runtime.feed_ok(turn_completed("turn-1", "completed"));
    assert!(turn_is(&done, TurnState::Completed));
}

#[test]
fn planning_stays_read_only_and_ends_with_the_next_message() {
    use SessionAccessMode::{Plan, WorkspaceWrite};
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let egress = runtime.command(new_session(None)).unwrap();
    let id = request_id(&egress);
    runtime.feed_expect(
        json!({"id":id,"result":{
            "thread":{"id":"thread-1"},"model":"gpt-plan","reasoningEffort":"high",
            "collaborationMode":{"mode":"plan","settings":{"model":"gpt-plan"}}
        }}),
        "a thread that was planning before a restart",
    );
    for (index, (access, sandbox, mode)) in [
        (WorkspaceWrite, "workspaceWrite", Some("default")),
        (Plan, "readOnly", Some("plan")),
        (Plan, "readOnly", Some("plan")),
        (WorkspaceWrite, "workspaceWrite", Some("default")),
        (WorkspaceWrite, "workspaceWrite", None),
    ]
    .into_iter()
    .enumerate()
    {
        let egress = runtime
            .command(prompt_command("go", &format!("client-{index}"), access))
            .unwrap();
        let sent: Value = serde_json::from_slice(egress.frame().payload()).unwrap();
        assert_eq!(sent["params"]["approvalPolicy"], "never");
        assert_eq!(sent["params"]["sandboxPolicy"]["type"], sandbox);
        assert_eq!(
            sent["params"].get("collaborationMode"),
            mode.map(|mode| json!({
                "mode":mode,"settings":{"model":"gpt-plan","reasoning_effort":"high"}
            }))
            .as_ref(),
            "message {index}"
        );
        let turn = format!("turn-{index}");
        runtime.feed_expect(
            json!({"id":request_id(&egress),"result":{"turn":{"id":turn}}}),
            "prompt response",
        );
        runtime.feed_expect(turn_started(&turn), "turn start");
        runtime.feed_expect(turn_completed(&turn, "completed"), "turn end");
    }
}
