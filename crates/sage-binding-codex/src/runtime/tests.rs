#[cfg(windows)]
use crate::test_identity::version_line;
use crate::test_identity::{MANAGED_CODEX_HOME, user_agent};
#[cfg(windows)]
use sage_acp_protocol::codex_protocol::{OBSERVED_PROTOCOL_IDENTITY, PINNED_PROTOCOL_IDENTITY};
use serde_json::{Value, json};

use super::*;
#[cfg(windows)]
use crate::CodexProjectRootAuthority;
use crate::Platform;
use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterIdentity, AdapterRuntimeError, EgressResolution, Frame,
    HarnessAdapter, IncrementalFrameDecoder, Prompt, ResourceMapper, test_support::FixedMapper,
    test_support::json_frame, test_support::prompt_command,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
#[cfg(windows)]
use sage_acp_protocol::contract::ProjectGeneration;
use sage_acp_protocol::{
    contract::{
        RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId, SageProjectId, SageRootId,
    },
    intent::{ExternalId, NormalizedPayload, SafeResourceRef},
    lifecycle::{ItemLifecycle, TurnState},
    permissions::PermissionDecision,
};
#[cfg(windows)]
use sage_project::ProjectRootAuthority;
#[cfg(windows)]
use sage_test_support::temp_dir::TestTempDir;

mod artifact_stream_tests;
mod background_terminal_tests;
#[cfg(windows)]
mod batch_launch_tests;
mod browser_mcp_tests;
mod duplicate_terminal_probe;
mod foreign_thread_tests;
mod fork_tests;
mod hook_and_progress_events;
mod mcp_oauth_tests;
mod mcp_tests;
mod model_choice;
mod model_identity;
mod native_turn_tests;
#[cfg(feature = "fixture")]
mod notice_journey_tests;
mod notice_tests;
mod remaining_events;
mod revert_tests;
mod saved_diff_tests;
mod session_title_tests;
mod skill_command_tests;
#[cfg(feature = "fixture")]
mod skills_journey_tests;
#[cfg(feature = "fixture")]
mod steer_journey_tests;
mod title_request_tests;
mod usage_tests;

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

fn resume_session(model: Option<&str>) -> AdapterCommand {
    AdapterCommand::ResumeSession {
        external_session_id: ExternalId::new("thread", "thread-1").unwrap(),
        native_root: r"C:\repo".into(),
        model: model_id(model),
    }
}

fn astra_page(id: u64, efforts: &[(&str, &str)]) -> Value {
    let efforts: Vec<Value> = efforts
        .iter()
        .map(|(effort, description)| json!({"reasoningEffort":effort,"description":description}))
        .collect();
    json!({"id":id,"result":{"data":[{
        "id":"gpt-6-astra","displayName":"GPT-6 Astra","isDefault":true,
        "defaultReasoningEffort":"medium","supportedReasoningEfforts":efforts
    }],"nextCursor":null}})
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

const ASTRA: Option<&str> = Some("gpt-6-astra");
const MEDIUM_HIGH: &[(&str, &str)] = &[("medium", "Balanced"), ("high", "Deep")];

fn answer(runtime: &mut CodexRuntime, command: AdapterCommand, result: Value) -> AdapterBatch {
    let id = request_id(&runtime.command(command).unwrap());
    runtime.feed_ok(json!({"id":id,"result":result}))
}

fn hydration_id(runtime: &mut CodexRuntime) -> u64 {
    request_id(&runtime.model_config_hydration().unwrap().unwrap())
}

fn astra_catalog(
    command: AdapterCommand,
    result: Value,
    efforts: &[(&str, &str)],
) -> (CodexRuntime, AdapterBatch) {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let ready = answer(&mut runtime, command, result);
    let list_id = hydration_id(&mut runtime);
    runtime.feed_ok(astra_page(list_id, efforts));
    (runtime, ready)
}

fn config_json(runtime: &impl HarnessAdapter) -> Value {
    serde_json::to_value(runtime.session_config().unwrap()).unwrap()
}

fn current_value(runtime: &impl HarnessAdapter) -> Value {
    config_json(runtime)["configOptions"][0]["currentValue"].clone()
}

fn option_count(runtime: &CodexRuntime) -> usize {
    runtime
        .session_config()
        .map_or(0, |config| config.config_options.as_slice().len())
}

fn assert_astra_model_only(runtime: &CodexRuntime) {
    let config = runtime.session_config().unwrap();
    let wire = serde_json::to_value(&config).unwrap();
    assert_eq!(wire["configOptions"].as_array().unwrap().len(), 1);
    assert_eq!(wire["configOptions"][0]["category"], "model");
    assert_eq!(wire["configOptions"][0]["currentValue"], "gpt-6-astra");
    assert_eq!(
        config.confirmed_model.unwrap().name.unwrap().as_str(),
        "GPT-6 Astra"
    );
}

fn effort_mutation(value: &str) -> sage_acp_protocol::session_config::ConfigMutation {
    use sage_acp_protocol::session_config::{ConfigId, ConfigMutation, ConfigValue};
    ConfigMutation::Option {
        config_id: ConfigId::new("configId", "effort").unwrap(),
        value: ConfigValue::Select {
            value: ConfigId::new("value", value).unwrap(),
        },
    }
}

fn effort_intent(value: &str) -> sage_acp_protocol::session_config::ConfigIntent {
    use sage_acp_protocol::{
        contract::SageChatId,
        scheduler::RuntimeOwner,
        session_config::{ConfigIntent, ConfigRevision},
    };
    ConfigIntent {
        owner: RuntimeOwner {
            project_id: SageProjectId::parse("project-1").unwrap(),
            chat_id: SageChatId::parse("chat-1").unwrap(),
            session_id: SageAgentSessionId::parse("session-codex-runtime").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        expected_config_revision: ConfigRevision::first(),
        mutation: effort_mutation(value),
    }
}

fn ignored_late(batch: &AdapterBatch) -> bool {
    matches!(batch.events(), [AdapterEvent::IgnoredLate])
}

fn session_ready(batch: &AdapterBatch) -> bool {
    matches!(batch.events(), [AdapterEvent::SessionReady { .. }])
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

#[test]
fn bound_turn_applies_catalog_pages_even_before_prompt_dispatch() {
    let mut runtime = fixture_runtime();
    ready_with_reported_config(&mut runtime, Some("selected"), Some("high"));
    let list_id = hydration_id(&mut runtime);
    runtime.finish_model_config_hydration();
    let batch = runtime.feed_ok(json!({"id":list_id,"result":{
        "data":[{"id":"selected","displayName":"Selected","isDefault":true,
            "defaultReasoningEffort":"high","supportedReasoningEfforts":[
                {"reasoningEffort":"high","description":"Deep"}]}],"nextCursor":"page-2"
    }}));
    assert!(ignored_late(&batch));
    assert!(batch.egress().is_empty());
    assert_eq!(current_value(&runtime), "high");
    let selected = runtime.selected_model.as_ref().unwrap();
    assert_eq!(selected.id.as_str(), "selected");
    let page = AdapterCommand::ModelPage { cursor: None };
    assert!(runtime.command(page).is_err());
}

#[test]
fn catalog_rpc_failure_is_ignored_and_session_stays_promptable() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let list_id = hydration_id(&mut runtime);
    let batch =
        runtime.feed_ok(json!({"id":list_id,"error":{"code":-32601,"message":"Method not found"}}));
    assert!(ignored_late(&batch));
    assert!(batch.egress().is_empty());
    assert!(runtime.session_config().is_none());
    let continued = runtime.command(prompt("continue", "catalog-failure"));
    assert!(continued.is_ok());
}

#[test]
fn codex_session_requests_model_efforts_after_becoming_ready() {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let thread = json!({"thread":{"id":"thread-1"}});
    let batch = answer(&mut runtime, new_session(ASTRA), thread);
    assert!(session_ready(&batch));
    assert!(batch.egress().is_empty());
    let hydration = runtime.model_config_hydration().unwrap().unwrap();
    let request: Value = serde_json::from_slice(hydration.frame().payload()).unwrap();
    assert_eq!(request["method"], "model/list");
}

#[test]
fn codex_model_list_exposes_supported_thinking_levels() {
    let (runtime, ready) = astra_catalog(
        new_session(ASTRA),
        json!({"thread":{"id":"thread-1"},"model":"gpt-6-astra","reasoningEffort":"medium"}),
        &[("low", "Quick"), ("medium", "Balanced"), ("high", "Deep")],
    );
    assert!(ready.egress().is_empty());
    let config = config_json(&runtime);
    assert_eq!(config["configOptions"][0]["category"], "effort");
    assert_eq!(config["configOptions"][0]["currentValue"], "medium");
    assert_eq!(config["configOptions"][0]["options"][2]["value"], "high");
}

#[test]
fn codex_model_without_efforts_hides_thinking_config() {
    let (runtime, _) = astra_catalog(
        new_session(ASTRA),
        json!({"thread":{"id":"thread-1"},"model":"gpt-6-astra"}),
        &[],
    );
    assert_astra_model_only(&runtime);
}

#[test]
fn model_efforts_accept_the_exact_collection_limit() {
    let mut runtime = fixture_runtime();
    ready_with_reported_config(&mut runtime, Some("model"), Some("effort-0"));
    let list_id = hydration_id(&mut runtime);
    let efforts: Vec<_> = (0..32)
        .map(|index| json!({"reasoningEffort":format!("effort-{index}"),"description":"Deep"}))
        .collect();
    runtime.feed_ok(json!({"id":list_id,"result":{"data":[{
        "id":"model","displayName":"Model","isDefault":true,
        "defaultReasoningEffort":"effort-0","supportedReasoningEfforts":efforts
    }],"nextCursor":null}}));
    let config = config_json(&runtime);
    let options = config["configOptions"][0]["options"].as_array().unwrap();
    assert_eq!(options.len(), 32);
}

#[test]
fn model_effort_pages_with_invalid_fields_or_collections_are_ignored_and_stop_paging() {
    for efforts in [
        json!([{"reasoningEffort":"e".repeat(513),"description":"Deep"}]),
        json!([{"reasoningEffort":"high","description":"Deep\0"}]),
        json!((0..33).map(|index| json!({"reasoningEffort":format!("effort-{index}"),"description":"Deep"})).collect::<Vec<_>>()),
        json!({"reasoningEffort":"high","description":"not an array"}),
    ] {
        for partial in [false, true] {
            let (mut runtime, list_id) = model_page_rejection::runtime_waiting_for_effort_page(partial);
            model_page_rejection::assert_invalid_model_page_is_ignored(
                &mut runtime, list_id, json!({"data":[{
                    "id":"model","displayName":"Model","isDefault":true,
                    "supportedReasoningEfforts":efforts
                }],"nextCursor":"third"}),
            );
        }
    }
}

#[test]
fn malformed_model_effort_pages_are_ignored_and_stop_paging() {
    for partial in [false, true] {
        let (mut runtime, list_id) = model_page_rejection::runtime_waiting_for_effort_page(partial);
        model_page_rejection::assert_invalid_model_page_is_ignored(
            &mut runtime,
            list_id,
            json!({"data":"not-an-array","nextCursor":"third"}),
        );
    }
}

#[test]
fn over_budget_model_effort_pages_truncate_cleanly_without_poisoning() {
    let efforts: Vec<Value> = (0..17)
        .map(|index| json!({"reasoningEffort":format!("effort-{index}"),"description":"x".repeat(8_192)}))
        .collect();
    for partial in [false, true] {
        let (mut runtime, list_id) = model_page_rejection::runtime_waiting_for_effort_page(partial);
        let batch = runtime.feed_expect(
            json!({"id":list_id,"result":{"data":[{
                "id":"gpt-6-astra","displayName":"GPT-6 Astra","isDefault":true,
                "defaultReasoningEffort":"effort-0",
                "supportedReasoningEfforts":efforts
            }],"nextCursor":"third"}}),
            "over-budget catalog page truncates cleanly without poisoning",
        );
        assert!(
            matches!(batch.events(), [AdapterEvent::Models { models, .. }] if models.is_empty())
        );
        assert!(!runtime.poisoned);
        let next = prompt(
            "continue after truncated catalog page",
            "truncated-catalog-page",
        );
        assert!(runtime.command(next).is_ok());
    }
}

#[test]
fn resumed_thread_without_requested_model_uses_actual_model_efforts() {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    answer(
        &mut runtime,
        resume_session(None),
        json!({"thread":{"id":"thread-1"},"model":"non-default","reasoningEffort":"high"}),
    );
    let list_id = hydration_id(&mut runtime);
    runtime.feed_ok(json!({"id":list_id,"result":{"data":[{
        "id":"default","displayName":"Default","isDefault":true,
        "defaultReasoningEffort":"medium",
        "supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"Balanced"}]
    },{
        "id":"non-default","displayName":"Non-default","isDefault":false,
        "defaultReasoningEffort":"low",
        "supportedReasoningEfforts":[
            {"reasoningEffort":"low","description":"Fast"},
            {"reasoningEffort":"high","description":"Deep"}
        ]
    }],"nextCursor":null}}));
    let config = config_json(&runtime);
    assert_eq!(config["configOptions"][0]["currentValue"], "high");
    assert_eq!(config["configOptions"][0]["options"][0]["value"], "low");
    assert_eq!(config["configOptions"][0]["options"][1]["value"], "high");
}

#[test]
fn resumed_codex_thread_uses_reported_effort_not_catalog_default() {
    let (runtime, _) = astra_catalog(
        resume_session(ASTRA),
        json!({"thread":{"id":"thread-1"},"model":"gpt-6-astra","reasoningEffort":"high"}),
        MEDIUM_HIGH,
    );
    assert_eq!(current_value(&runtime), "high");
}

#[test]
fn resumed_codex_thread_without_reported_effort_hides_thinking_config() {
    let (runtime, _) = astra_catalog(
        resume_session(ASTRA),
        json!({"thread":{"id":"thread-1"},"model":"gpt-6-astra"}),
        MEDIUM_HIGH,
    );
    assert_astra_model_only(&runtime);
}

#[test]
fn starting_resume_clears_model_page_effort_until_current_effort_is_known() {
    let mut runtime = fixture_runtime();
    ready_with_reported_config(&mut runtime, ASTRA, Some("medium"));
    let page = AdapterCommand::ModelPage { cursor: None };
    let list = runtime.command(page).unwrap();
    runtime.feed_ok(astra_page(request_id(&list), &[("medium", "Balanced")]));
    let options = runtime.session_config().unwrap().config_options;
    assert_eq!(options.as_slice().len(), 2);
    let resume = runtime.command(resume_session(ASTRA)).unwrap();
    assert_eq!(option_count(&runtime), 0);
    runtime.feed_ok(json!({"id":request_id(&resume),"result":{"thread":{"id":"thread-1"}}}));
    assert_eq!(option_count(&runtime), 0);
}

#[test]
fn session_effort_survives_thread_started_before_or_after_response() {
    for (resume, started_first) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut runtime = fixture_runtime();
        initialize(&mut runtime);
        let command = if resume {
            resume_session(ASTRA)
        } else {
            new_session(ASTRA)
        };
        let request = runtime.command(command).unwrap();
        let started = json!({"method":"thread/started","params":{"thread":{"id":"thread-1"}}});
        let response = json!({"id":request_id(&request),"result":{
            "thread":{"id":"thread-1"},"model":"gpt-6-astra","reasoningEffort":"high"
        }});
        if started_first {
            let notification = runtime.feed_ok(started);
            assert!(
                notification
                    .events()
                    .iter()
                    .all(|event| !matches!(event, AdapterEvent::SessionReady { .. }))
            );
            assert!(session_ready(&runtime.feed_ok(response)));
        } else {
            assert!(session_ready(&runtime.feed_ok(response)));
            assert!(ignored_late(&runtime.feed_ok(started)));
        }
        let list_id = hydration_id(&mut runtime);
        runtime.feed_ok(astra_page(list_id, MEDIUM_HIGH));
        assert_eq!(current_value(&runtime), "high");
    }
}

#[test]
fn catalog_effort_byte_bound_survives_configuration_and_turn_start() {
    let mut runtime = fixture_runtime();
    ready_with_reported_config(&mut runtime, Some("model"), Some("medium"));
    let effort = "e".repeat(512);
    let list_id = hydration_id(&mut runtime);
    runtime.feed_ok(json!({"id":list_id,"result":{"data":[{
        "id":"model","displayName":"Model","isDefault":true,
        "defaultReasoningEffort":"medium","supportedReasoningEfforts":[
            {"reasoningEffort":"medium","description":"Balanced"},
            {"reasoningEffort":effort,"description":"Deep"}
        ]
    }],"nextCursor":null}}));
    let intent = effort_intent(&effort);
    assert!(runtime.configure(&intent).unwrap().is_none());
    let before = runtime.session_config().unwrap();
    let wire = serde_json::to_value(&before).unwrap();
    assert_eq!(wire["configOptions"][0]["currentValue"], effort);
    let oversized = sage_acp_protocol::session_config::ConfigIntent {
        mutation: effort_mutation(&format!("{effort}x")),
        ..intent
    };
    assert!(runtime.configure(&oversized).is_err());
    assert_eq!(runtime.session_config().unwrap(), before);
    let turn = runtime.command(prompt("keep full bounded effort", "bounded-effort"));
    let request: Value = serde_json::from_slice(turn.unwrap().frame().payload()).unwrap();
    assert_eq!(request["params"]["effort"], effort);
}

#[test]
fn codex_thinking_change_is_local_and_reaches_the_next_turn_start() {
    use sage_acp_core::{ConfigChannel, NativeRuntime};
    use std::sync::Arc;
    let (runtime, ready) = astra_catalog(
        new_session(ASTRA),
        json!({"thread":{"id":"thread-1"},"model":"gpt-6-astra","reasoningEffort":"medium"}),
        MEDIUM_HIGH,
    );
    assert!(ready.egress().is_empty());
    let intent = effort_intent("high");
    let channel = Arc::new(ConfigChannel::default());
    channel.reserve(intent.owner.clone());
    let config = runtime.session_config().unwrap();
    channel.update(&intent.owner, config).unwrap();
    channel.publish(&intent.owner);
    let owner = intent.owner.clone();
    let mut runtime: NativeRuntime = NativeRuntime::new(runtime);
    runtime.attach_config(owner.clone(), Arc::clone(&channel));
    assert!(runtime.configure(&intent).unwrap().is_none());
    let published = serde_json::to_value(channel.snapshot(&owner).unwrap().config).unwrap();
    assert_eq!(published["configOptions"][0]["currentValue"], "high");
    assert!(!runtime.config_pending());
    let invalid = sage_acp_protocol::session_config::ConfigIntent {
        expected_config_revision: channel.snapshot(&owner).unwrap().config_revision,
        mutation: effort_mutation("unsupported"),
        ..intent
    };
    assert!(runtime.configure(&invalid).is_err());
    let page = AdapterCommand::ModelPage { cursor: None };
    let page = runtime.command(page).unwrap();
    runtime.feed_ok(astra_page(request_id(&page), MEDIUM_HIGH));
    assert_eq!(current_value(&runtime), "high");
    let turn = runtime.command(prompt("use selected effort", "effort-turn"));
    let request: Value = serde_json::from_slice(turn.unwrap().frame().payload()).unwrap();
    assert_eq!(request["method"], "turn/start");
    assert_eq!(request["params"]["effort"], "high");
    let schema: Value = serde_json::from_slice(include_bytes!(
        "../../../../src-tauri/testdata/acp/codex/observed-effort-schema.json"
    ))
    .unwrap();
    let methods = schema["clientRequestMethods"].as_array().unwrap();
    assert!(methods.contains(&request["method"]));
    assert!(!methods.contains(&json!("thread/settings/update")));
    assert_eq!(schema["reasoningEffort"]["type"], "string");
}

#[test]
fn thread_started_notification_waits_for_the_pending_new_session_response() {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let request = runtime.command(new_session(None)).expect("new session");
    let batch = runtime.feed_expect(
        json!({"method":"thread/started","params":{"thread":{"id":"thread-native"}}}),
        "pinned Codex thread-started notification",
    );
    assert!(ignored_late(&batch));
    assert!(
        batch.egress().is_empty(),
        "thread notification does not send a Goal RPC before the session response"
    );
    let ready = runtime
        .feed_ok(json!({"id":request_id(&request),"result":{"thread":{"id":"thread-native"}}}));
    assert!(session_ready(&ready));
}

#[test]
fn thread_started_notification_after_start_response_is_ignored_late() {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let request = runtime.command(new_session(None)).expect("new session");
    let id = request_id(&request);
    runtime.feed_expect(
        json!({"id":id,"result":{"thread":{"id":"thread-native"}}}),
        "thread-start response",
    );
    let late = runtime.feed_expect(
        json!({"method":"thread/started","params":{"thread":{"id":"thread-native"}}}),
        "late pinned Codex thread-started notification",
    );
    assert!(ignored_late(&late));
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

fn subagent_activity(thread: &str, id: &str, child: &str, kind: &str) -> Value {
    json!({"method":"item/completed","params":{
        "threadId":thread,"turnId":"turn-1","item":{
            "id":id,"type":"subAgentActivity",
            "agentThreadId":child,"agentPath":"Worker","kind":kind
        }
    }})
}

fn mcp_status(name: &str, status: &str, thread: &str, error: Value) -> Value {
    json!({
        "method": "mcpServer/startupStatus/updated",
        "params": {
            "error": error,
            "failureReason": null,
            "name": name,
            "status": status,
            "threadId": thread
        }
    })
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
    answer(
        &mut runtime,
        new_session(None),
        json!({"thread":{"id":"thread-1"}}),
    );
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
fn dynamic_browse_call_is_answered_without_a_synthetic_transcript_event() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let batch = runtime.feed_expect(
        json!({"id":"browse-1","method":"item/tool/call","params":{
            "threadId":"thread-1","turnId":"turn-1","callId":"call-1",
            "tool":"sage_browse","arguments":{"url":"http://127.0.0.1:43124/proof"}
        }}),
        "admitted dynamic browse call",
    );
    assert!(batch.events().is_empty());
    assert_eq!(batch.egress().len(), 1);
    let reply: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(
        reply,
        json!({"id":"browse-1","result":{
            "success":true,
            "contentItems":[{"type":"inputText","text":"http://127.0.0.1:43124/proof"}]
        }})
    );
}

#[test]
fn notification_first_turn_start_ignores_the_late_response_state_regression() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let egress = runtime
        .command(prompt("Inspect only", "notification-first"))
        .unwrap();
    let id = request_id(&egress);
    let running = runtime.feed_ok(json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-notification-first"}
    }}));
    assert!(turn_is(&running, TurnState::Running));
    let late = runtime.feed_ok(json!({"id":id,"result":{"turn":{"id":"turn-notification-first"}}}));
    assert!(ignored_late(&late));
}

#[test]
fn completed_notification_first_turn_admits_the_next_turn_started() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let first = runtime
        .command(prompt("Run one bounded command", "first-command"))
        .unwrap();
    let first_id = request_id(&first);
    runtime.feed_ok(turn_started("turn-1"));
    runtime.feed_ok(turn_completed("turn-1", "completed"));
    let late_first = runtime.feed_ok(json!({"id":first_id,"result":{"turn":{"id":"turn-1"}}}));
    assert!(matches!(
        late_first.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    let second = runtime
        .command(prompt("Follow up without editing", "second-follow-up"))
        .unwrap();
    let second_id = request_id(&second);
    let started = runtime.feed_ok(turn_started("turn-2"));
    assert!(turn_is(&started, TurnState::Running));
    let late_second = runtime.feed_ok(json!({"id":second_id,"result":{"turn":{"id":"turn-2"}}}));
    assert!(ignored_late(&late_second));
    for invalid in [
        turn_started_on("foreign-thread", "turn-2"),
        turn_started("unexpected-turn"),
    ] {
        assert!(matches!(
            runtime.feed(invalid),
            Err(AdapterRuntimeError::Operation)
        ));
    }
}

#[test]
fn learned_child_thread_turn_start_does_not_reject_parent_session() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    runtime.feed_expect(
        json!({"method":"item/completed","params":{
            "threadId":"thread-1","turnId":"turn-1","item":{
                "id":"spawn-1","type":"collabAgentToolCall","status":"completed",
                "tool":"spawnAgent","senderThreadId":"thread-1",
                "receiverThreadIds":["child-1"],
                "agentsStates":{"child-1":{"status":"running"}}
            }
        }}),
        "spawn item",
    );
    let child = runtime.feed(turn_started_on("child-1", "child-turn-1"));
    assert!(ignored_late(&child.unwrap()));
    runtime.feed_expect(
        subagent_activity("thread-1", "activity-1", "child-2", "started"),
        "subagent activity",
    );
    let activity_child = runtime.feed_ok(turn_started_on("child-2", "child-turn-2"));
    assert!(ignored_late(&activity_child));
    let child_thread =
        runtime.feed_ok(json!({"method":"thread/started","params":{"thread":{"id":"child-2"}}}));
    assert!(ignored_late(&child_thread));
}

#[test]
fn native_child_identity_parent_activity_stays_separate_from_display() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let batch = runtime.feed_ok(subagent_activity(
        "thread-1",
        "activity-native",
        "child-native",
        "started",
    ));
    assert!(matches!(batch.events(),
        [AdapterEvent::ChildThreadItem { id, child_thread_id, payload: NormalizedPayload::Collaboration { agent_key: Some(display), .. }, .. }]
            if id.external_id.as_str() == "activity-native"
                && child_thread_id.as_str() == "child-native"
                && display.as_str() == "child-native"
    ));
}

#[test]
fn native_child_identity_terminal_only_activity_is_admitted_from_exact_parent() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let batch = runtime.feed_ok(subagent_activity(
        "thread-1",
        "activity-terminal",
        "child-terminal",
        "completed",
    ));
    assert!(matches!(batch.events(),
        [AdapterEvent::ChildThreadItem { lifecycle: ItemLifecycle::Completed, child_thread_id, .. }]
            if child_thread_id.as_str() == "child-terminal"
    ));
    let foreign = subagent_activity(
        "foreign-thread",
        "activity-foreign",
        "child-foreign",
        "completed",
    );
    assert!(matches!(
        runtime.feed(foreign),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn synthetic_child_command_notification_is_retained_without_a_parent_item() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    runtime.enable_observed_goal_for_test();
    running_turn(&mut runtime);
    runtime.feed_ok(subagent_activity(
        "thread-1",
        "activity-native",
        "child-native",
        "started",
    ));
    let child = runtime.feed_ok(json!({"method":"item/completed","params":{
        "threadId":"child-native","turnId":"child-turn-1","item":{
            "id":"command-1","type":"commandExecution","status":"completed",
            "command":"rg TODO src","aggregatedOutput":"done","exitCode":0
        }
    }}));
    assert!(matches!(child.events(),
        [AdapterEvent::ChildLiveItem { child_thread_id, child_turn_id, item_id, payload: NormalizedPayload::ToolCall { .. }, .. }]
            if child_thread_id.as_str() == "child-native"
                && child_turn_id.as_str() == "child-turn-1"
                && item_id.as_str() == "command-1"
    ));
}

#[test]
fn oldest_child_notification_after_more_than_32_children_keeps_parent_alive() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    for index in 1..=34 {
        let (id, child) = (format!("activity-{index}"), format!("child-{index}"));
        runtime.feed_expect(
            subagent_activity("thread-1", &id, &child, "started"),
            "child activity",
        );
    }
    let oldest = runtime.feed_expect(
        turn_started_on("child-1", "child-turn-1"),
        "oldest child must not tear down the parent",
    );
    assert!(ignored_late(&oldest));
    assert!(matches!(
        runtime.feed(json!({"id":999,"result":{}})),
        Err(AdapterRuntimeError::Operation)
    ));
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
fn observed_cli_binding_accepts_its_own_initialize_identity() {
    let (_cli, binding) = observed_binding("sage-observed-codex-runtime", "codex");
    assert_ne!(binding.binding_digest_hex(), binding.artifact_digest());
    let binding = std::sync::Arc::new(binding);
    let mut runtime = admitted_runtime(binding, 22, "session-observed-cli").unwrap();
    let initialized = initialize_observed(&mut runtime);
    assert!(matches!(
        initialized.unwrap().events(),
        [AdapterEvent::Initialized { .. }]
    ));
}

#[cfg(windows)]
#[test]
fn an_observed_pinned_binding_publishes_its_own_identity_not_the_pinned_package() {
    let (_cli, binding) = observed_binding("sage-observed-codex-identity", "codex-cli");
    let admitted = binding.capability_ceiling().unwrap();
    let protocol = admitted.protocol_version.as_str();
    assert_eq!(protocol, OBSERVED_PROTOCOL_IDENTITY);
    assert_ne!(protocol, PINNED_PROTOCOL_IDENTITY);
    let binding = std::sync::Arc::new(binding);
    let mut runtime = admitted_runtime(binding, 23, "session-observed-identity").unwrap();
    let initialized = initialize_observed(&mut runtime).unwrap();
    let [AdapterEvent::Initialized { capabilities }] = initialized.events() else {
        panic!("observed initialize publishes a capability snapshot");
    };
    let protocol = capabilities.protocol_version.as_str();
    assert_eq!(protocol, OBSERVED_PROTOCOL_IDENTITY);
    assert!(capabilities.new_session && capabilities.prompt && capabilities.cancel);
    assert!(!capabilities.load_session);
    assert!(matches!(
        runtime.command(AdapterCommand::LoadSession {
            external_session_id: ExternalId::new("external", "thread-1").unwrap(),
        }),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn observed_remote_control_status_notification_is_ignored_during_initialization() {
    let mut runtime = fixture_runtime();
    let notification = runtime.feed_expect(
        json!({
            "method": "remoteControl/status/changed",
            "params": {
                "environmentId": null,
                "installationId": "installation-observed",
                "serverName": "windows-host",
                "status": "disabled"
            }
        }),
        "recognized operational notification",
    );
    assert!(ignored_late(&notification));
}

#[test]
fn observed_idle_thread_status_notification_is_ignored_during_ready_handoff() {
    let mut runtime = fixture_runtime();
    let notification = runtime.feed_expect(
        json!({
            "emittedAtMs": 1_788_261_366_663_u64,
            "method": "thread/status/changed",
            "params": {"status": { "type": "idle" }, "threadId": "thread-observed"}
        }),
        "observed idle notification is informational",
    );
    assert!(ignored_late(&notification));
}

#[test]
fn observed_active_thread_status_notification_is_ignored_before_turn_started() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    runtime
        .command(prompt("Inspect only", "active-status"))
        .expect("prompt");
    let notification = runtime.feed_expect(
        json!({
            "method": "thread/status/changed",
            "params": {
                "status": { "type": "active", "activeFlags": [] },
                "threadId": "thread-observed"
            }
        }),
        "observed active notification is informational before turn start",
    );
    assert!(ignored_late(&notification));
    let started = runtime.feed_expect(
        json!({"method":"turn/started","params":{
            "threadId":"thread-1","turn":{"id":"turn-active-status"}
        }}),
        "turn start follows active status",
    );
    assert!(turn_is(&started, TurnState::Running));
}

#[test]
fn observed_system_error_thread_status_fails_the_pending_turn_without_tearing_down_the_session() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    runtime
        .command(prompt("Reply with PONG", "system-error"))
        .expect("prompt");
    let notification = runtime.feed_expect(
        json!({
            "emittedAtMs": 1_790_173_669_835_u64,
            "method": "thread/status/changed",
            "params": {"status": { "type": "systemError" }, "threadId": "thread-1"}
        }),
        "system errors end the pending turn",
    );
    assert!(turn_failed(&notification));
    let retry = runtime.command(prompt("Retry with PONG", "system-error-retry"));
    assert!(retry.is_ok());
}

#[test]
fn observed_goal_cleared_notification_is_ignored_during_ready_handoff() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let notification = runtime.feed_expect(
        json!({"method": "thread/goal/cleared", "params": { "threadId": "thread-1" }}),
        "observed goal clear is informational during handoff",
    );
    assert!(ignored_late(&notification));
}

#[cfg(windows)]
#[test]
fn admitted_observed_codex_hydrates_goal_and_bounds_existing_mutations() {
    use sage_acp_core::{GoalAction, NativeRpcReply};
    let goal = |status: &str| {
        json!({
            "objective":"Ship safely","status":status,"tokenBudget":1000,
            "tokensUsed":42,"timeUsedSeconds":125,"createdAt":1795300000,"updatedAt":1795300005
        })
    };
    let (_cli, binding) = observed_binding("sage-observed-goal", "codex-cli");
    let binding = std::sync::Arc::new(binding);
    let mut runtime = admitted_runtime(binding, 24, "session-observed-goal").unwrap();
    let initialize = runtime.command(AdapterCommand::Initialize).unwrap();
    runtime.feed_ok(observed_initialize_response(request_id(&initialize)));
    let thread = json!({"thread":{"id":"thread-goal"}});
    let ready = answer(&mut runtime, new_session(None), thread);
    assert!(session_ready(&ready));
    assert!(ready.egress().is_empty());
    let egress = runtime.goal_get().unwrap().expect("observed goal get");
    let get: Value = serde_json::from_slice(egress.frame().payload()).unwrap();
    assert_eq!(get["method"], "thread/goal/get");
    assert_eq!(get["params"]["threadId"], "thread-goal");
    runtime.feed_ok(json!({"id":get["id"],"result":{"goal":goal("active")}}));
    let objective =
        |runtime: &CodexRuntime| runtime.goal_state().unwrap().objective().map(str::to_owned);
    assert_eq!(objective(&runtime).as_deref(), Some("Ship safely"));
    let pause = runtime.mutate_goal(GoalAction::PauseExisting).unwrap();
    let pause_wire: Value = serde_json::from_slice(pause.frame().payload()).unwrap();
    assert_eq!(pause_wire["method"], "thread/goal/set");
    assert_eq!(
        pause_wire["params"],
        json!({"threadId":"thread-goal","status":"paused"})
    );
    runtime.feed_ok(json!({"id":pause_wire["id"],"result":{"goal":goal("paused")}}));
    let reply = runtime.take_native_rpc_reply();
    assert_eq!(reply, Some(NativeRpcReply::GoalApplied));
    assert_eq!(runtime.take_native_rpc_reply(), None);
    let clear = runtime.mutate_goal(GoalAction::ClearExisting).unwrap();
    let clear_wire: Value = serde_json::from_slice(clear.frame().payload()).unwrap();
    assert_eq!(clear_wire["method"], "thread/goal/clear");
    assert_eq!(clear_wire["params"], json!({"threadId":"thread-goal"}));
    let refused = runtime.feed(json!({"id":clear_wire["id"],"result":{"cleared":false}}));
    assert_eq!(
        refused.err(),
        Some(AdapterRuntimeError::GoalMutationRejected)
    );
    assert_eq!(objective(&runtime).as_deref(), Some("Ship safely"));
    let clear = runtime.mutate_goal(GoalAction::ClearExisting).unwrap();
    let clear_wire: Value = serde_json::from_slice(clear.frame().payload()).unwrap();
    let denied =
        runtime.feed(json!({"id":clear_wire["id"],"error":{"code":-1,"message":"denied"}}));
    assert_eq!(
        denied.err(),
        Some(AdapterRuntimeError::GoalMutationRejected)
    );
    assert_eq!(objective(&runtime).as_deref(), Some("Ship safely"));
    let clear = runtime.mutate_goal(GoalAction::ClearExisting).unwrap();
    runtime
        .resolve_egress(clear.into_token(), EgressResolution::DeliveryUnknown)
        .unwrap();
    assert_eq!(runtime.goal_state().unwrap().availability(), "unavailable");
    assert!(runtime.mutate_goal(GoalAction::ClearExisting).is_err());
}

#[test]
fn goal_updates_are_ignored_for_the_live_thread_and_rejected_for_a_foreign_one() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let notification = runtime.feed_expect(
        json!({"method": "thread/goal/updated", "params": { "threadId": "thread-1", "goal": {} }}),
        "Codex-owned goal state must not tear the runtime down",
    );
    assert!(ignored_late(&notification));
    let foreign = json!({
        "method": "thread/goal/updated",
        "params": { "threadId": "thread-foreign", "goal": {} }
    });
    assert!(matches!(
        runtime.feed(foreign),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn unrecognized_thread_status_notification_degrades_to_ignored_late() {
    let mut runtime = fixture_runtime();
    let notification = runtime.feed_expect(
        json!({
            "method": "thread/status/changed",
            "params": {"status": { "type": "running" }, "threadId": "thread-observed"}
        }),
        "unknown thread status enum degrades to IgnoredLate",
    );
    assert!(ignored_late(&notification));
}

#[test]
fn historical_usage_replayed_during_resume_is_ignored_without_an_active_turn() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let usage = runtime.feed_expect(
        json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": "thread-1",
                "turnId": "historical-turn",
                "tokenUsage": { "last": { "inputTokens": 8, "outputTokens": 3 } }
            }
        }),
        "bounded historical usage is informational during resume",
    );
    assert!(ignored_late(&usage));
}

#[test]
fn observed_mcp_startup_status_notification_is_ignored_during_activation() {
    let mut runtime = fixture_runtime();
    let notification = runtime.feed_expect(
        mcp_status("developer", "starting", "thread-observed", Value::Null),
        "recognized operational notification",
    );
    assert!(ignored_late(&notification));
}

#[test]
fn observed_mcp_ready_status_notification_is_ignored_during_turn_start() {
    let mut runtime = fixture_runtime();
    let thread = "f12d7062-15e0-4d7b-94a2-8a52382a4611";
    let mut ready = mcp_status("developer", "ready", thread, Value::Null);
    ready["emittedAtMs"] = json!(1_787_930_996_883_u64);
    let notification = runtime.feed_expect(ready, "observed operational ready notification");
    assert!(ignored_late(&notification));
}

#[test]
fn observed_mcp_cancelled_status_notification_is_ignored_during_activation() {
    let mut runtime = fixture_runtime();
    let cancelled = mcp_status("developer", "cancelled", "thread-observed", Value::Null);
    assert!(runtime.feed(cancelled).is_ok());
}

#[test]
fn failed_optional_browser_mcp_does_not_abort_chat_activation() {
    let failed = json!("MCP client for `sage-browser` failed to start");
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let request = runtime.command(new_session(None)).unwrap();
    runtime.feed_expect(
        mcp_status(
            "sage-browser",
            "failed",
            "foreign-thread",
            json!("Stale browser helper failed"),
        ),
        "pre-bind foreign failure remains bounded",
    );
    let notification = runtime.feed(mcp_status(
        "sage-browser",
        "failed",
        "thread-observed",
        failed.clone(),
    ));
    assert!(
        notification.is_ok(),
        "optional browser failure must not fail activation"
    );
    let started = runtime
        .feed_ok(json!({"method":"thread/started","params":{"thread":{"id":"thread-observed"}}}));
    assert!(ignored_late(&started));
    let started = runtime
        .feed_ok(json!({"id":request_id(&request),"result":{"thread":{"id":"thread-observed"}}}));
    assert!(matches!(
        started.events(),
        [AdapterEvent::SessionReady { .. }, AdapterEvent::Error(NormalizedPayload::Error { code, .. })]
            if code.as_str() == "browserMcpUnavailable"
    ));
    let repeated = runtime.feed_ok(mcp_status(
        "sage-browser",
        "failed",
        "thread-observed",
        failed,
    ));
    assert!(ignored_late(&repeated));
}

#[test]
fn unknown_mcp_startup_status_degrades_to_ignored_late() {
    let mut runtime = fixture_runtime();
    let unknown = mcp_status("developer", "unknown", "thread-observed", Value::Null);
    let batch = runtime.feed_expect(
        unknown,
        "unknown MCP startup status degrades to IgnoredLate",
    );
    assert!(ignored_late(&batch));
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

#[test]
fn metadata_only_runtime_cannot_build_a_process_launch_contract() {
    let mut runtime = fixture_runtime();
    let unavailable = Some(AdapterRuntimeError::LaunchUnavailable);
    assert_eq!(runtime.launch_spec().err(), unavailable);
}

#[cfg(windows)]
#[test]
fn runtime_launch_uses_the_exact_consumed_root_when_same_ids_name_another_identity() {
    let base = TestTempDir::new("sage-codex-root-identity");
    let exact = base.join("exact");
    let substitute = base.join("substitute");
    std::fs::create_dir_all(&exact).unwrap();
    std::fs::create_dir_all(&substitute).unwrap();
    let registration = crate::CodexBindingRegistration::admitted_for_test();
    let binding = registration.refresh().unwrap();
    let project_id = launch_project_id();
    let root_id = launch_root_id();
    let generation = ProjectGeneration::ZERO;
    let exact_authority = CodexProjectRootAuthority::for_test(
        ProjectRootAuthority::for_test(project_id.clone(), generation, root_id.clone(), &exact)
            .unwrap(),
    );
    let substitute_authority =
        ProjectRootAuthority::for_test(project_id, generation, root_id, &substitute).unwrap();
    let mut runtime = CodexRuntime::from_admitted_binding(
        binding,
        exact_authority,
        RuntimeEpoch::new(24).expect("epoch"),
        SageAgentSessionId::parse("session-root-identity").expect("session"),
    )
    .unwrap();

    let spec = runtime.launch_spec().unwrap();

    assert_eq!(spec.project_root.as_path(), exact.canonicalize().unwrap());
    assert_ne!(spec.project_root.as_path(), substitute_authority.as_path());
    let unavailable = Some(AdapterRuntimeError::LaunchUnavailable);
    assert_eq!(runtime.launch_spec().err(), unavailable);
    drop(spec);
    drop(substitute_authority);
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

fn redacted_with_one_location(payload: &NormalizedPayload) -> bool {
    matches!(
        payload,
        NormalizedPayload::ToolCall {
            output_summary: Some(output),
            locations,
            ..
        } if !output.as_str().contains("opaque-command-credential")
            && !output.as_str().contains("private")
            && !output.as_str().contains("file:///")
            && locations.as_slice().len() == 1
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
fn sparse_command_updates_preserve_and_explicitly_clear_typed_fields_on_one_item() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);

    let initial = runtime.feed_expect(
        started_command(
            "command-1",
            json!({
                "aggregatedOutput":"\"Bearer\",  \t\r\nopaque-command-credential path=C:\\private file:///secret",
                "commandActions":[{
                    "type":"read","command":"cat src/lib.rs","name":"read source",
                    "path":"C:\\repo\\src\\lib.rs"
                }]
            }),
        ),
        "initial command",
    );
    let AdapterEvent::Item {
        id: first_id,
        payload,
        ..
    } = &initial.events()[0]
    else {
        panic!("initial command item")
    };
    assert!(redacted_with_one_location(payload));
    let patched = runtime.feed_expect(
        started_command(
            "command-1",
            json!({
                "aggregatedOutput":"\"Bearer:\",  \t\r\nopaque-command-credential path=C:\\private file:///secret"
            }),
        ),
        "same-status command patch",
    );
    let AdapterEvent::Item {
        id: patched_id,
        payload,
        ..
    } = &patched.events()[0]
    else {
        panic!("patched command item")
    };
    assert_eq!(
        first_id, patched_id,
        "same external command remains one item"
    );
    assert!(redacted_with_one_location(payload));
    let preserved = runtime.feed_expect(started_command("command-1", json!({})), "sparse command");
    let AdapterEvent::Item { payload, .. } = &preserved.events()[0] else {
        panic!("preserved command item")
    };
    assert!(redacted_with_one_location(payload));

    let cleared = runtime.feed_expect(
        started_command(
            "command-1",
            json!({"aggregatedOutput":null,"commandActions":[]}),
        ),
        "explicit clear",
    );
    let AdapterEvent::Item {
        id: cleared_id,
        payload,
        ..
    } = &cleared.events()[0]
    else {
        panic!("cleared command item")
    };
    assert_eq!(first_id, cleared_id, "clear patches the same command item");
    assert!(matches!(
        payload,
        NormalizedPayload::ToolCall { locations, .. }
            if locations.as_slice().is_empty()
    ));
}

#[test]
fn command_start_and_completion_share_one_tool_call_item() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);

    let started = runtime.feed_expect(started_command("command-one", json!({})), "command start");
    let completed = runtime.feed_expect(
        command_item(
            "item/completed",
            "thread-1",
            "turn-1",
            "command-one",
            "completed",
            json!({"aggregatedOutput":"done"}),
        ),
        "command completion",
    );

    let [
        AdapterEvent::Item {
            id: started_id,
            lifecycle: ItemLifecycle::Started,
            payload: NormalizedPayload::ToolCall { .. },
            ..
        },
    ] = started.events()
    else {
        panic!("typed command start")
    };
    let [
        AdapterEvent::Item {
            id: completed_id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::ToolCall { .. },
            ..
        },
    ] = completed.events()
    else {
        panic!("typed command completion")
    };
    assert_eq!(started_id, completed_id);
}

#[test]
fn a_started_command_carries_its_redacted_command_line_within_a_bounded_label() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);

    let command_line = format!(
        "{}--token sk-live-secret",
        "cargo test --package sage-long-package-name ".repeat(20)
    );
    let started = runtime.feed_expect(
        started_command("command-label", json!({"command":command_line})),
        "labelled command",
    );
    let AdapterEvent::Item {
        payload:
            NormalizedPayload::ToolCall {
                label,
                input_summary,
                ..
            },
        ..
    } = &started.events()[0]
    else {
        panic!("started command call")
    };
    assert!(label.as_str().chars().count() <= 201);
    assert!(label.as_str().ends_with('…'));
    assert!(label.as_str().starts_with("cargo test --package"));
    let input = input_summary.as_ref().expect("retained command line");
    assert!(input.as_str().len() > label.as_str().len());
    assert!(!input.as_str().contains("sk-live-secret"));
    assert!(input.as_str().contains("[redacted]"));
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

fn output_delta(item: &str, delta: &str) -> Value {
    delta_event("item/commandExecution/outputDelta", item, delta)
}

#[test]
fn command_output_deltas_use_one_safe_scoped_snapshot_and_flush_only_on_terminal() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);

    let started = runtime.feed_expect(
        started_command(
            "command-delta",
            json!({"commandActions":[{
                "type":"read","command":"type src\\lib.rs","name":"read source",
                "path":"C:\\repo\\src\\lib.rs"
            }]}),
        ),
        "tracked empty command",
    );
    let AdapterEvent::Item {
        id: command_id,
        payload: NormalizedPayload::ToolCall { locations, .. },
        ..
    } = &started.events()[0]
    else {
        panic!("typed command start")
    };
    assert_eq!(locations.as_slice().len(), 1);

    let prefix = runtime.feed_expect(output_delta("command-delta", "Bearer"), "bearer prefix");
    assert!(matches!(
        prefix.events(),
        [AdapterEvent::Item {
            id,
            payload: NormalizedPayload::ToolCall { output_summary: None, locations, .. },
            ..
        }] if id == command_id && locations.as_slice().len() == 1
    ));

    let credential = runtime.feed_expect(
        output_delta("command-delta", " opaque-credential "),
        "bearer completion",
    );
    let credential_debug = format!("{:?}", credential.events());
    assert!(!credential_debug.contains("opaque-credential"));
    assert!(credential_debug.contains("[redacted]"));

    runtime.feed_expect(output_delta("command-delta", "C:\\Users"), "path prefix");
    let path = runtime.feed_expect(
        output_delta("command-delta", "\\private "),
        "path completion",
    );
    let path_debug = format!("{:?}", path.events());
    assert!(!path_debug.contains("Users"));
    assert!(!path_debug.contains("private"));
    assert!(path_debug.contains("[path]"));

    let terminal = runtime.feed_expect(
        command_item(
            "item/completed",
            "thread-1",
            "turn-1",
            "command-delta",
            "completed",
            json!({}),
        ),
        "omitted terminal aggregate flushes preserved safe output",
    );
    assert!(matches!(
        terminal.events(),
        [AdapterEvent::Item { id, lifecycle: ItemLifecycle::Completed, .. }] if id == command_id
    ));
    let late = runtime.feed_expect(
        output_delta("command-delta", "late "),
        "late output is ignored",
    );
    assert!(ignored_late(&late));
    assert!(matches!(
        runtime.feed(output_delta("unknown-command", "never ")),
        Err(AdapterRuntimeError::Operation)
    ));
    let mut foreign = output_delta("unknown-command", "never ");
    foreign["params"]["threadId"] = json!("foreign-thread");
    assert!(matches!(
        runtime.feed(foreign),
        Err(AdapterRuntimeError::Operation)
    ));
}

fn streamed_views(runtime: &mut CodexRuntime, item: &str, deltas: &[&str]) -> Vec<String> {
    deltas
        .iter()
        .copied()
        .chain(["\n"])
        .map(|delta| {
            let batch = runtime.feed_expect(message_delta(item, delta), "delta");
            let AdapterEvent::Item {
                payload: NormalizedPayload::Text { text },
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
fn a_turn_that_ends_before_its_reply_completes_shows_the_reply_whole() {
    for status in ["interrupted", "failed", "completed"] {
        let mut runtime = fixture_runtime();
        ready(&mut runtime);
        running_turn(&mut runtime);
        for delta in ["Stopped mid", "-word 这是没有空格的", "回答"] {
            runtime.feed_expect(message_delta("reply", delta), "delta");
        }
        let batch = runtime.feed_expect(turn_completed("turn-1", status), "terminal");
        assert!(
            matches!(
                batch.events(),
                [AdapterEvent::Item { payload: NormalizedPayload::Text { text }, .. }, AdapterEvent::Turn { .. }, ..]
                    if text.as_str() == "Stopped mid-word 这是没有空格的回答"
            ),
            "{status}: {:?}",
            batch.events()
        );
    }
}

fn open_replies(count: usize) -> CodexRuntime {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    for index in 0..count {
        runtime.feed_expect(
            message_delta(&format!("reply-{index}"), "done now"),
            "delta",
        );
    }
    runtime
}

fn drained(first: AdapterBatch, held: impl FnMut() -> Option<AdapterBatch>) -> Vec<AdapterBatch> {
    std::iter::once(first)
        .chain(std::iter::from_fn(held))
        .collect()
}

fn whole_replies(batches: &[AdapterBatch]) -> usize {
    let limit = sage_core::limits::LIMITS
        .queues
        .journal_facts_per_transaction as usize;
    batches
        .iter()
        .inspect(|batch| assert!(batch.events().len() <= limit))
        .flat_map(AdapterBatch::events)
        .filter(|event| {
            matches!(event, AdapterEvent::Item { payload: NormalizedPayload::Text { text }, .. }
                if text.as_str() == "done now")
        })
        .count()
}

#[test]
fn a_turn_end_drains_every_open_reply_whole_before_its_terminal_event() {
    for count in [128, 129] {
        let mut runtime = open_replies(count);
        let first = runtime.feed_expect(turn_completed("turn-1", "completed"), "terminal");
        let batches = drained(first, || runtime.held_batch().expect("held batch"));
        assert!(batches.len() > 1, "{count}: one batch cannot hold them all");
        assert_eq!(whole_replies(&batches), count);
        let events: Vec<_> = batches.iter().flat_map(AdapterBatch::events).collect();
        let terminal = events
            .iter()
            .position(
                |event| matches!(event, AdapterEvent::Turn { state, .. } if state.is_terminal()),
            )
            .expect("terminal turn");
        assert_eq!(terminal, events.len() - 1, "{count}: the turn ends last");
    }
}

#[test]
fn replies_open_when_the_output_ends_drain_whole_in_bounded_batches() {
    for count in [128, 129] {
        let mut runtime = open_replies(count);
        let mut replies = sage_acp_core::HeldOutput::of(
            runtime.unfinished_replies().expect("unfinished replies"),
        );
        let first = replies.next_batch().expect("batch").expect("a reply");
        let batches = drained(first, || replies.next_batch().expect("batch"));
        assert_eq!(whole_replies(&batches), count);
    }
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
            [AdapterEvent::Item { payload: NormalizedPayload::Text { text }, .. }, AdapterEvent::Turn { .. }, ..]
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

#[test]
fn streaming_deltas_emit_complete_snapshots_and_plus_one_poison_clears_buffers() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    let cases = [
        ("item/agentMessage/delta", "text-1", "hel", "lo ", "hello "),
        (
            "item/reasoning/summaryTextDelta",
            "thought-1",
            "thin",
            "k\n",
            "think\n",
        ),
        ("item/plan/delta", "plan-1", "step ", "one", "step "),
    ];
    for (method, item, first, second, expected) in cases {
        runtime.feed_expect(delta_event(method, item, first), "first delta");
        let batch = runtime.feed_expect(delta_event(method, item, second), "second delta");
        let AdapterEvent::Item { payload, .. } = &batch.events()[0] else {
            panic!("snapshot item")
        };
        let actual = match payload {
            NormalizedPayload::Text { text } => text.as_str(),
            NormalizedPayload::ThoughtSummary { summary } | NormalizedPayload::Plan { summary } => {
                summary.as_str()
            }
            _ => panic!("textual snapshot"),
        };
        assert_eq!(actual, expected);
    }
    for (item, first, second, forbidden) in [
        ("split-bearer", "Bearer ", "secret-value", "secret-value"),
        ("split-key", "sk-", "private", "private"),
    ] {
        runtime.feed_expect(message_delta(item, first), "split prefix");
        let batch = runtime.feed_expect(message_delta(item, second), "split suffix");
        assert!(!format!("{:?}", batch.events()).contains(forbidden));
    }
    assert_eq!(runtime.snapshots.len(), 5);
    runtime.feed_expect(turn_completed("turn-1", "completed"), "terminal");
    assert_eq!(runtime.snapshots.len(), 0);

    let mut bounded = fixture_runtime();
    ready(&mut bounded);
    running_turn(&mut bounded);
    bounded.feed_expect(message_delta("full", &"x".repeat(262_144)), "exact bound");
    assert_eq!(bounded.snapshots.bytes(), 262_144);
    bounded.feed_expect(
        message_delta("full", "x"),
        "over-cap streaming delta clips cleanly without poisoning",
    );
    assert_eq!(bounded.snapshots.bytes(), 262_144);
    assert!(!bounded.poisoned);
    assert!(bounded.command(AdapterCommand::Cancel).is_ok());
}

#[test]
fn model_resume_load_close_commands_are_capability_driven_and_delimiter_free() {
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let external = ExternalId::new("external", "thread-1").expect("external");
    let commands = [
        AdapterCommand::ModelPage { cursor: None },
        AdapterCommand::ResumeSession {
            external_session_id: external.clone(),
            native_root: r"C:\repo".into(),
            model: None,
        },
        AdapterCommand::LoadSession {
            external_session_id: external,
        },
    ];
    for command in commands {
        let egress = runtime.command(command).expect("supported command");
        assert!(!egress.frame().payload().contains(&b'\n'));
        assert!(!egress.frame().payload().contains(&b'\r'));
    }

    let mut ready_runtime = fixture_runtime();
    ready(&mut ready_runtime);
    let close = ready_runtime
        .command(AdapterCommand::CloseSession)
        .expect("close");
    let wire: Value = serde_json::from_slice(close.frame().payload()).expect("close json");
    assert_eq!(wire["method"], "thread/unsubscribe");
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
fn codex_always_allow_uses_session_decision_only_for_supported_requests() {
    use sage_acp_protocol::intent::PermissionOptionKind::{AllowAlways, AllowOnce, RejectOnce};
    let mut limited = active_runtime();
    let batch = limited.feed_expect(
        command_approval(
            "limited-command",
            "limited-tool",
            json!({"availableDecisions":["decline","accept"]}),
        ),
        "limited permission",
    );
    assert_eq!(offered_kinds(&batch), [RejectOnce, AllowOnce]);
    let always = resolve("string:limited-command", PermissionDecision::ALLOW_ALWAYS);
    assert!(limited.command(always).is_err());

    let malformed = limited.feed_expect(
        command_approval(
            "malformed-command",
            "malformed-tool",
            json!({"availableDecisions":"acceptForSession"}),
        ),
        "malformed decisions permission",
    );
    assert_eq!(offered_kinds(&malformed), [RejectOnce]);
    let always = resolve("string:malformed-command", PermissionDecision::ALLOW_ALWAYS);
    assert!(limited.command(always).is_err());

    let ordered = limited.feed_expect(
        command_approval(
            "ordered-command",
            "ordered-tool",
            json!({"availableDecisions":["decline","acceptForSession","accept"]}),
        ),
        "ordered permission",
    );
    assert_eq!(
        offered_kinds(&ordered),
        [RejectOnce, AllowAlways, AllowOnce]
    );

    for (method, null_decisions) in [
        ("item/commandExecution/requestApproval", false),
        ("item/commandExecution/requestApproval", true),
        ("item/fileChange/requestApproval", false),
    ] {
        let mut runtime = active_runtime();
        let extra = if null_decisions {
            json!({"availableDecisions":null})
        } else {
            json!({})
        };
        let request = frame(approval(
            json!("approval-session"),
            method,
            "tool-session",
            extra,
        ));
        let batch = runtime.ingest(&request, &MAPPER).expect("permission");
        assert!(offered_kinds(&batch).contains(&AllowAlways));
        let reply = runtime
            .command(resolve(
                "string:approval-session",
                PermissionDecision::ALLOW_ALWAYS,
            ))
            .expect("session approval");
        let response: Value = serde_json::from_slice(reply.frame().payload()).unwrap();
        assert_eq!(response["result"]["decision"], "acceptForSession");
    }

    let mut runtime = active_runtime();
    let batch = runtime.feed_expect(
        approval(
            json!("approval-profile"),
            "item/permissions/requestApproval",
            "tool-profile",
            json!({}),
        ),
        "permission",
    );
    assert!(!offered_kinds(&batch).contains(&AllowAlways));
    let always = resolve("string:approval-profile", PermissionDecision::ALLOW_ALWAYS);
    assert!(runtime.command(always).is_err());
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
fn allow_once_preserves_numeric_codex_jsonrpc_request_id() {
    let mut runtime = active_runtime();
    runtime.feed_expect(
        approval(
            json!(17),
            "item/commandExecution/requestApproval",
            "tool-numeric",
            json!({}),
        ),
        "numeric permission",
    );
    let allow = runtime
        .command(resolve("number:17", PermissionDecision::AllowOnce))
        .expect("numeric allow");
    let body = reply_json(&allow, "json");
    assert_eq!(body["id"], json!(17));
    assert!(body["id"].is_number());
}

#[test]
fn numeric_and_string_codex_jsonrpc_request_ids_do_not_alias() {
    let mut runtime = active_runtime();
    let method = "item/commandExecution/requestApproval";
    let numeric = frame(approval(json!(17), method, "tool-numeric", json!({})));
    let string = frame(approval(json!("17"), method, "tool-string", json!({})));
    let numeric_batch = runtime
        .ingest(&numeric, &MAPPER)
        .expect("numeric permission");
    let string_batch = runtime.ingest(&string, &MAPPER).expect("string permission");
    let AdapterEvent::PermissionRequest {
        external_request_id: numeric_id,
        ..
    } = &numeric_batch.events()[0]
    else {
        panic!("numeric permission request")
    };
    let AdapterEvent::PermissionRequest {
        external_request_id: string_id,
        ..
    } = &string_batch.events()[0]
    else {
        panic!("string permission request")
    };
    assert_eq!(numeric_id.as_str(), "number:17");
    assert_eq!(string_id.as_str(), "string:17");
    assert_ne!(numeric_id, string_id);

    let string_allow = runtime
        .command(resolve("string:17", PermissionDecision::AllowOnce))
        .expect("string allow");
    assert_eq!(reply_json(&string_allow, "string json")["id"], json!("17"));
    let numeric_allow = runtime
        .command(resolve("number:17", PermissionDecision::AllowOnce))
        .expect("numeric remains pending");
    assert_eq!(reply_json(&numeric_allow, "numeric json")["id"], json!(17));
}

#[test]
fn permissions_approval_allow_once_uses_the_permissions_response_shape() {
    let mut runtime = active_runtime();
    let request = frame(approval(
        json!("approval-permissions"),
        "item/permissions/requestApproval",
        "tool-permissions",
        json!({}),
    ));
    runtime.ingest(&request, &MAPPER).expect("permission");

    let allow = runtime
        .command(resolve(
            "string:approval-permissions",
            PermissionDecision::AllowOnce,
        ))
        .expect("later allow");
    let result = &reply_json(&allow, "allow json")["result"];
    assert_eq!(result, &json!({"permissions": {}}));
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

#[test]
fn harness_neutral_batches_enforce_count_and_actual_byte_limits() {
    assert!(AdapterBatch::new(vec![AdapterEvent::Acknowledged; 128], Vec::new()).is_ok());
    assert!(matches!(
        AdapterBatch::new(vec![AdapterEvent::Acknowledged; 129], Vec::new()),
        Err(AdapterRuntimeError::BatchCount)
    ));

    let large = || {
        AdapterEvent::Unsupported(NormalizedPayload::Unsupported {
            external_kind: SafeText::new("kind", "future").expect("kind"),
            summary: SafeText::new("summary", "x".repeat(16_384)).expect("summary"),
        })
    };
    let batch = AdapterBatch::new((0..128).map(|_| large()).collect(), Vec::new())
        .expect("two MiB remains below four MiB journal batch");
    assert!(batch.actual_bytes() > 2_000_000);
    let (events, egress) = batch.into_parts();
    assert_eq!(events.len(), 128);
    assert!(egress.is_empty());

    let identity = AdapterIdentity {
        binding_digest: [1; 32],
        runtime_epoch: RuntimeEpoch::new(1).expect("epoch"),
        session_id: SageAgentSessionId::parse("session-batch").expect("session"),
        external_id: ExternalId::new("item", "item-large").expect("item"),
        turn_id: Some(ExternalId::new("turn", "turn-large").expect("turn")),
        turn_client_message_id: Some(RequiredText::new("client", "client-large").expect("client")),
    };
    let item = || AdapterEvent::Item {
        id: identity.clone(),
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload: NormalizedPayload::Text {
            text: SafeText::new("text", "x".repeat(262_144)).expect("text"),
        },
    };
    assert!(AdapterBatch::new((0..15).map(|_| item()).collect(), Vec::new()).is_ok());
    assert!(matches!(
        AdapterBatch::new((0..16).map(|_| item()).collect(), Vec::new()),
        Err(AdapterRuntimeError::BatchBytes)
    ));
}

mod cancel_contract_tests;

#[path = "tests/model_page_rejection.rs"]
mod model_page_rejection;

#[test]
fn slash_commands_are_empty_when_codex_has_not_advertised_any() {
    let runtime = CodexRuntime::fixture(Platform::WindowsX86_64);
    assert!(runtime.available_commands().snapshot().commands.is_empty());
    let invented = runtime.available_commands().validate(0, "/invented");
    assert!(invented.is_err());
}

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
