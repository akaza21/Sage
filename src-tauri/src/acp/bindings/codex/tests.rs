use sage_test_support::test_diagnostics::capture_diagnostics;
use serde_json::{Map, Value, json};

use crate::acp::transcript_quote::Prompt;
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId},
    intent::{ExternalId, NormalizedPayload, SafeResourceRef},
    lifecycle::{ServerRequestState, TurnState},
};

use super::incoming::{ItemUpdateMode, UNPROJECTED_DIAGNOSTIC};
use super::test_identity::{MANAGED_CODEX_HOME, user_agent, version_line};
use super::*;
use super::{incoming::IngressError, request::RequestKind, state::AdapterError};
use crate::acp::bindings::adapter::ResourceMapper;
use sage_acp_protocol::codex_protocol::{PINNED_CODEX_VERSION, PINNED_PROTOCOL_IDENTITY};

mod command_summary_tests;
mod file_change_sequence_tests;
#[cfg(feature = "acp-fixture")]
mod mcp_progress_hook_journey_tests;
mod mcp_progress_hook_tests;
mod prompt_image_tests;
mod request_evidence;
mod session_action_tests;
mod terminal_error_tests;

struct Mapper;

#[test]
fn the_protocol_identity_names_the_pinned_version_and_schema_prefix() {
    assert!(CODEX_SCHEMA_SHA256.starts_with(sage_acp_protocol::pinned_schema_prefix!()));
    assert_eq!(
        PINNED_PROTOCOL_IDENTITY,
        format!(
            "codex-app-server-{PINNED_CODEX_VERSION}-{}",
            &CODEX_SCHEMA_SHA256[..8]
        )
    );
}

#[test]
fn native_service_gates_admit_only_exact_managed_or_observed_identity() {
    assert!(sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
        PINNED_PROTOCOL_IDENTITY
    ));
    assert!(sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
        sage_acp_protocol::codex_protocol::OBSERVED_PROTOCOL_IDENTITY
    ));
    let (major, rest) = PINNED_CODEX_VERSION.split_once('.').unwrap();
    let minor: u64 = rest.split_once('.').unwrap().0.parse().unwrap();
    let next_minor = format!("{major}.{}.0", minor + 1);
    for unknown in [
        "codex-app-server-0.146.0-d3992fec".to_owned(),
        "codex-app-server-observed-0.146.0".to_owned(),
        format!("codex-app-server-observed-{next_minor}"),
        format!("codex-app-server-{PINNED_CODEX_VERSION}-unknown"),
    ] {
        assert!(
            !sage_acp_protocol::codex_protocol::speaks_pinned_protocol(&unknown),
            "{unknown}"
        );
    }
}

impl ResourceMapper for Mapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, sage_acp_protocol::intent::UnavailableResourceReason> {
        (absolute_path == r"C:\repo\src\lib.rs")
            .then(|| {
                SafeResourceRef::new(SageRootId::parse("root-one").unwrap(), "src/lib.rs").unwrap()
            })
            .ok_or(sage_acp_protocol::intent::UnavailableResourceReason::Foreign)
    }
}

fn adapter() -> CodexAdapter {
    CodexAdapter::for_test(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-one").unwrap(),
    )
}

fn initialize_result(id: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "id": id,
        "result": {
            "userAgent": user_agent("sage", "unknown"),
            "codexHome": MANAGED_CODEX_HOME,
            "platformFamily": "windows",
            "platformOs": "windows"
        }
    }))
    .unwrap()
}

fn negotiate(adapter: &mut CodexAdapter) {
    let request = adapter.initialize(900).unwrap();
    assert!(!request.bytes.ends_with(b"\n"));
    let IngressDisposition::Events(events) =
        adapter.ingest(&initialize_result(900), &Mapper).unwrap()
    else {
        panic!()
    };
    assert!(matches!(events[0], IncomingEvent::Initialized { .. }));
    assert!(!adapter.initialized().unwrap().ends_with(b"\n"));
}

fn ready(adapter: &mut CodexAdapter) {
    negotiate(adapter);
    adapter
        .start(1, &adapter.project_root(r"C:\repo".into()).unwrap(), None)
        .unwrap();
    let response = br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#;
    assert!(matches!(
        adapter.ingest(response, &Mapper).unwrap(),
        IngressDisposition::Events(_)
    ));
}

fn observed_goal_ready(adapter: &mut CodexAdapter) {
    adapter.enable_observed_goal_for_test();
    adapter.initialize(900).unwrap();
    adapter
        .ingest(
            &serde_json::to_vec(&json!({"id":900,"result":{
                "userAgent":user_agent("Codex Desktop", "dumb"),
                "codexHome":r"C:\Users\test\.codex",
                "platformFamily":"windows","platformOs":"windows"
            }}))
            .unwrap(),
            &Mapper,
        )
        .unwrap();
    adapter
        .start(1, &adapter.project_root(r"C:\repo".into()).unwrap(), None)
        .unwrap();
    adapter
        .ingest(
            br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#,
            &Mapper,
        )
        .unwrap();
}

#[test]
fn managed_sends_goal_get_after_session_start() {
    let mut adapter = adapter();
    ready(&mut adapter);
    let request = adapter.goal_get(44).unwrap();
    let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
    assert_eq!(wire["method"], "thread/goal/get");
    assert_eq!(wire["params"]["threadId"], "thread-1");
    assert_eq!(adapter.goal_state().availability(), "loading");
}

#[test]
fn only_observed_existing_goal_can_emit_a_paused_status_mutation() {
    let mut managed = adapter();
    ready(&mut managed);
    assert!(managed.goal_pause(60).is_err());

    let mut observed = adapter();
    observed_goal_ready(&mut observed);
    assert!(observed.goal_pause(60).is_err());
    observed.goal_updated(&serde_json::json!({
        "objective":"Keep the native goal","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005
    }));
    let request = observed.goal_pause(60).unwrap();
    let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
    assert_eq!(wire["method"], "thread/goal/set");
    assert_eq!(
        wire["params"],
        serde_json::json!({"threadId":"thread-1","status":"paused"})
    );
    assert!(!observed.has_active_turn());
}

#[test]
fn clear_requires_an_observed_existing_goal_and_projects_only_confirmed_clear() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    assert!(adapter.goal_clear(61).is_err());
    adapter.goal_updated(&json!({
        "objective":"Keep the native goal","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005
    }));
    let request = adapter.goal_clear(61).unwrap();
    let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
    assert_eq!(wire["method"], "thread/goal/clear");
    assert_eq!(wire["params"], json!({"threadId":"thread-1"}));
    assert!(adapter.goal_clear(62).is_err());
    let refusal = adapter
        .ingest(br#"{"id":61,"result":{"cleared":false}}"#, &Mapper)
        .unwrap();
    assert_eq!(refusal, IngressDisposition::GoalMutationRejected);
    assert_eq!(
        adapter.goal_state().objective(),
        Some("Keep the native goal")
    );
    adapter.goal_clear(63).unwrap();
    let accepted = adapter
        .ingest(br#"{"id":63,"result":{"cleared":true}}"#, &Mapper)
        .unwrap();
    assert_eq!(accepted, IngressDisposition::GoalMutationApplied);
    assert_eq!(adapter.goal_state().availability(), "noGoal");
}

#[test]
fn native_goal_replies_decode_integer_timestamps_for_get_and_pause() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(80).unwrap();
    let reply = br#"{"id":80,"result":{"goal":{"threadId":"thread-1","objective":"Ship safely","status":"active","tokenBudget":40000,"tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005}}}"#;
    adapter.ingest(reply, &Mapper).unwrap();
    let projected = serde_json::to_value(adapter.goal_state()).unwrap();
    assert_eq!(projected["snapshot"]["createdAt"], "1795300000");
    assert_eq!(projected["snapshot"]["updatedAt"], "1795300005");
    assert_eq!(projected["snapshot"]["status"], "active");
    assert_eq!(projected["snapshot"]["tokenBudget"], 40000);

    adapter.goal_pause(81).unwrap();
    let reply = br#"{"id":81,"result":{"goal":{"threadId":"thread-1","objective":"Ship safely","status":"paused","tokenBudget":40000,"tokensUsed":8,"timeUsedSeconds":9,"createdAt":1795300000,"updatedAt":1795300009}}}"#;
    assert_eq!(
        adapter.ingest(reply, &Mapper).unwrap(),
        IngressDisposition::GoalMutationApplied
    );
    let projected = serde_json::to_value(adapter.goal_state()).unwrap();
    assert_eq!(projected["snapshot"]["createdAt"], "1795300000");
    assert_eq!(projected["snapshot"]["updatedAt"], "1795300009");
    assert_eq!(projected["snapshot"]["status"], "paused");
    assert_eq!(projected["snapshot"]["tokensUsed"], 8);
}

#[test]
fn native_goal_notifications_normalize_int64_timestamps_and_reject_other_types() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    let notification = json!({"method":"thread/goal/updated","params":{
        "threadId":"thread-1", "goal":{
            "threadId":"thread-1", "objective":"Ship safely", "status":"active",
            "tokenBudget":null, "tokensUsed":3,"timeUsedSeconds":5,
            "createdAt":i64::MIN,"updatedAt":i64::MAX
        }
    }});
    adapter
        .ingest(&serde_json::to_vec(&notification).unwrap(), &Mapper)
        .unwrap();
    let projected = serde_json::to_value(adapter.goal_state()).unwrap();
    assert_eq!(projected["snapshot"]["createdAt"], "-9223372036854775808");
    assert_eq!(projected["snapshot"]["updatedAt"], "9223372036854775807");
    for key in ["createdAt", "updatedAt"] {
        for invalid in [
            json!("1795300000"),
            Value::Null,
            json!(1.5),
            json!(u64::MAX),
        ] {
            let mut invalid_frame = notification.clone();
            invalid_frame["params"]["goal"][key] = invalid;
            adapter
                .ingest(&serde_json::to_vec(&invalid_frame).unwrap(), &Mapper)
                .unwrap();
            assert_eq!(adapter.goal_state().availability(), "unavailable");
        }
        let mut missing_field = notification.clone();
        missing_field["params"]["goal"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        adapter
            .ingest(&serde_json::to_vec(&missing_field).unwrap(), &Mapper)
            .unwrap();
        assert_eq!(adapter.goal_state().availability(), "unavailable");
    }
}

#[test]
fn newer_goal_notification_wins_over_late_pause_reply_and_refusal_is_nonfatal() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_updated(&json!({
        "objective":"Original","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005
    }));
    adapter.goal_pause(64).unwrap();
    adapter.goal_updated(&json!({
        "objective":"Newer","status":"blocked","tokensUsed":4,"timeUsedSeconds":6,"createdAt":1795300000,"updatedAt":1795300005
    }));
    adapter.ingest(br#"{"id":64,"result":{"goal":{"objective":"Original","status":"paused","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005}}}"#, &Mapper).unwrap();
    assert_eq!(adapter.goal_state().objective(), Some("Newer"));
    adapter.goal_pause(65).unwrap();
    let refusal = adapter
        .ingest(
            br#"{"id":65,"error":{"code":-1,"message":"denied"}}"#,
            &Mapper,
        )
        .unwrap();
    assert_eq!(refusal, IngressDisposition::GoalMutationRejected);
    assert_eq!(adapter.goal_state().objective(), Some("Newer"));
}

#[test]
fn malformed_pause_reply_is_refused_without_changing_the_observed_goal() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_updated(&json!({
        "objective":"Original","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005
    }));
    adapter.goal_pause(66).unwrap();
    let refusal = adapter.ingest(br#"{"id":66,"result":{"goal":{"objective":"Original","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005}}}"#, &Mapper).unwrap();
    assert_eq!(refusal, IngressDisposition::GoalMutationRejected);
    assert_eq!(adapter.goal_state().objective(), Some("Original"));
}

#[test]
fn newer_goal_notification_wins_over_late_get_response() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    let request = adapter.goal_get(44).expect("observed goal get");
    let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
    assert_eq!(wire["method"], "thread/goal/get");
    assert_eq!(wire["params"]["threadId"], "thread-1");
    adapter
        .ingest(
            br#"{"method":"thread/goal/updated","params":{"threadId":"thread-1","goal":{"objective":"newer goal","status":"active","tokensUsed":3,"timeUsedSeconds":5,"createdAt":1795300000,"updatedAt":1795300005}}}"#,
            &Mapper,
        )
        .unwrap();
    adapter
        .ingest(
            br#"{"id":44,"result":{"goal":{"objective":"older goal","status":"paused","tokensUsed":1,"timeUsedSeconds":2,"createdAt":1795300000,"updatedAt":1795300005}}}"#,
            &Mapper,
        )
        .unwrap();
    assert_eq!(adapter.goal_state().objective(), Some("newer goal"));
}

#[test]
fn goal_clear_notification_wins_over_late_get_response() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(45).unwrap();
    adapter
        .ingest(
            br#"{"method":"thread/goal/cleared","params":{"threadId":"thread-1"}}"#,
            &Mapper,
        )
        .unwrap();
    adapter.ingest(
        br#"{"id":45,"result":{"goal":{"objective":"stale","status":"active","tokensUsed":1,"timeUsedSeconds":2,"createdAt":1795300000,"updatedAt":1795300005}}}"#,
        &Mapper,
    ).unwrap();
    assert_eq!(adapter.goal_state().availability(), "noGoal");
}

#[test]
fn goal_get_null_hydrates_no_goal_without_creating_a_turn() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(46).unwrap();
    adapter
        .ingest(br#"{"id":46,"result":{"goal":null}}"#, &Mapper)
        .unwrap();
    assert_eq!(adapter.goal_state().availability(), "noGoal");
    assert!(!adapter.has_active_turn());
}

#[test]
fn malformed_native_goal_is_unavailable_without_tearing_down_the_chat() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(47).unwrap();
    assert!(
        adapter
            .ingest(br#"{"id":47,"result":{"goal":{"objective":""}}}"#, &Mapper)
            .is_ok()
    );
    assert_eq!(adapter.goal_state().availability(), "unavailable");
    assert!(
        adapter
            .ingest(
                br#"{"method":"thread/goal/updated","params":{"threadId":"thread-1","goal":{}}}"#,
                &Mapper
            )
            .is_ok()
    );
    assert_eq!(adapter.goal_state().availability(), "unavailable");
}

#[test]
fn malformed_goal_get_envelope_is_unavailable_without_tearing_down_the_chat() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(48).unwrap();
    assert!(
        adapter
            .ingest(br#"{"id":48,"result":null}"#, &Mapper)
            .is_ok()
    );
    assert_eq!(adapter.goal_state().availability(), "unavailable");
    assert!(!adapter.has_active_turn());
}

#[test]
fn unsafe_goal_counters_do_not_poison_the_chat_projection() {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    adapter.goal_get(49).unwrap();
    assert!(adapter
        .ingest(br#"{"id":49,"result":{"goal":{"objective":"counting","status":"active","tokensUsed":9007199254740992,"timeUsedSeconds":0,"createdAt":1795300000,"updatedAt":1795300005}}}"#, &Mapper)
        .is_ok());
    assert_eq!(adapter.goal_state().availability(), "unavailable");
}

fn arm_turn(adapter: &mut CodexAdapter, request_id: u64, client_id: &str) {
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    let client = RequiredText::new("client", client_id).unwrap();
    adapter.prompt(request_id, &prompt, &client).unwrap();
}

fn goal_ready_after_previous_turn() -> CodexAdapter {
    let mut adapter = adapter();
    observed_goal_ready(&mut adapter);
    arm_turn(&mut adapter, 50, "first-client");
    adapter
        .ingest(
            br#"{"id":50,"result":{"turn":{"id":"turn-previous"}}}"#,
            &Mapper,
        )
        .unwrap();
    adapter
        .ingest(br#"{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-previous","status":"completed"}}}"#, &Mapper)
        .unwrap();
    adapter.goal_updated(&serde_json::json!({
        "objective":"Continue bounded work","status":"active","tokensUsed":0,"timeUsedSeconds":0,"createdAt":1795300000,"updatedAt":1795300005
    }));
    arm_turn(&mut adapter, 51, "second-client");
    adapter
}

#[test]
fn goal_provisional_turn_rejects_reuse_of_the_previous_native_turn_id() {
    let mut response_collision = goal_ready_after_previous_turn();
    assert!(matches!(
        response_collision.ingest(
            br#"{"id":51,"result":{"turn":{"id":"turn-previous"}}}"#,
            &Mapper,
        ),
        Err(AdapterError::Ingress(IngressError::Identity))
    ));

    let mut started_collision = goal_ready_after_previous_turn();
    started_collision
        .ingest(br#"{"id":51,"result":{"turn":{"id":"turn-new"}}}"#, &Mapper)
        .unwrap();
    assert!(matches!(
        started_collision.ingest(
            br#"{"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-previous"}}}"#,
            &Mapper,
        ),
        Err(AdapterError::Ingress(IngressError::Identity))
    ));
}

#[test]
fn pinned_codex_uses_captured_read_only_spellings_per_request_shape() {
    let mut candidate = adapter();
    negotiate(&mut candidate);
    let root = candidate.project_root(r"C:\repo".into()).unwrap();
    let start = candidate.start(1, &root, None).unwrap();
    let value: Value = serde_json::from_slice(&start.bytes).unwrap();
    assert_eq!(value["method"], "thread/start");
    assert_eq!(value["params"]["sandbox"], "read-only");
    assert_eq!(value["params"]["approvalPolicy"], "never");
    assert_eq!(value["params"]["ephemeral"], false);
    assert!(value["params"].get("runtimeWorkspaceRoots").is_none());
    assert_eq!(
        value["params"]["dynamicTools"],
        json!([{
            "type": "function",
            "name": "sage_browse",
            "description": "Open a Sage Preview URL. Only loopback HTTP(S) URLs with an explicit port are allowed.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["url"],
                "properties": {"url": {"type": "string", "maxLength": 2048}}
            }
        }])
    );
    assert!(value.to_string().contains("sage_browse"));
    assert!(!value.to_string().contains("sage.read_text"));
    assert!(!value.to_string().contains("sage.apply_file"));
    candidate
        .ingest(
            br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#,
            &Mapper,
        )
        .unwrap();
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    let client = RequiredText::new("client", "client-read-only").unwrap();
    let turn = candidate.prompt(2, &prompt, &client).unwrap();
    let turn: Value = serde_json::from_slice(&turn.bytes).unwrap();
    assert_eq!(turn["params"]["approvalPolicy"], "never");
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(turn["params"]["sandboxPolicy"]["networkAccess"], false);

    let mut resume_adapter = adapter();
    negotiate(&mut resume_adapter);
    let thread = RequiredText::new("thread", "thread-resume").unwrap();
    let resume = resume_adapter.resume(3, &thread, &root, None).unwrap();
    let resume: Value = serde_json::from_slice(&resume.bytes).unwrap();
    assert_eq!(resume["params"]["approvalPolicy"], "never");
    assert_eq!(resume["params"]["sandbox"], "read-only");
    let caps = candidate.effective_capabilities().unwrap();
    assert!(caps.new_session && caps.resume_session && caps.prompt && caps.cancel);
    assert!(caps.multi_root_extension_schema_id.is_none());
    assert!(caps.rewind.fork_at && caps.active_turn_steer);
    assert!(candidate.project_root(r"repo".into()).is_err());
    assert!(candidate.project_root(r"C:\repo\bad:name".into()).is_err());
}

#[test]
fn pinned_codex_admits_ask_and_workspace_write_before_turn_start() {
    for mode in [
        sage_acp_protocol::access_mode::SessionAccessMode::Ask,
        sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite,
    ] {
        let mut candidate = adapter();
        negotiate(&mut candidate);
        let root = candidate.project_root(r"C:\repo".into()).unwrap();
        candidate.start(1, &root, None).unwrap();
        candidate
            .ingest(
                br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#,
                &Mapper,
            )
            .unwrap();
        let result = candidate.prompt_with_access_mode(
            2,
            &Prompt::new("prompt", "inspect").unwrap(),
            &RequiredText::new("client", "client-access-mode").unwrap(),
            mode,
        );
        let request = result.unwrap();
        let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
        assert_eq!(wire["method"], "turn/start");
        assert_eq!(wire["params"]["sandboxPolicy"]["networkAccess"], false);
        assert_eq!(
            wire["params"]["approvalPolicy"],
            if mode == sage_acp_protocol::access_mode::SessionAccessMode::Ask {
                "on-request"
            } else {
                "never"
            }
        );
    }
}

#[test]
fn pinned_codex_dispatches_saved_ask_as_read_only() {
    use sage_acp_protocol::access_mode::SessionAccessMode;

    let mut candidate = adapter();
    ready(&mut candidate);
    let requested = SessionAccessMode::Ask;
    let turn = candidate.prompt_with_access_mode(
        2,
        &Prompt::new("prompt", "inspect").unwrap(),
        &RequiredText::new("client", "client-ask").unwrap(),
        crate::acp::service::registry::access::effective_mode(
            "codex-app-server",
            PINNED_CODEX_VERSION,
            Some(requested),
            true,
        )
        .unwrap(),
    );
    assert!(turn.is_ok());
    let wire: Value = serde_json::from_slice(&turn.unwrap().bytes).unwrap();
    assert_eq!(wire["method"], "turn/start");
    assert_eq!(wire["params"]["approvalPolicy"], "never");
    assert_eq!(wire["params"]["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(requested, SessionAccessMode::Ask);
}

#[test]
fn request_ledger_is_bounded_and_rejects_duplicate_ids() {
    let mut adapter = adapter();
    negotiate(&mut adapter);
    adapter.models(1, None).unwrap();
    assert!(adapter.models(1, None).is_err());
    for id in 2..=16 {
        adapter.models(id, None).unwrap();
    }
    assert!(adapter.models(17, None).is_err());
}

fn observed_initialize(user_agent: &str) -> Map<String, Value> {
    Map::from_iter([
        ("userAgent".into(), json!(user_agent)),
        ("codexHome".into(), json!("/home/username/.codex")),
    ])
}

fn observed_initialize_accepted(result: &Map<String, Value>) -> bool {
    super::state::capabilities::valid_initialize_result(
        result,
        &version_line("codex-cli"),
        "",
        super::state::capabilities::InitializeIdentity::Observed,
    )
}

#[test]
fn an_observed_codex_starts_on_every_host_and_with_fields_sage_does_not_read() {
    let pinned = PINNED_CODEX_VERSION;
    for reported in [
        user_agent("Codex Desktop", "dumb"),
        format!("codex_cli_rs/{pinned} (Mac OS 15.1.0; arm64) iTerm.app/3.5.10 (sage; 0.1.0)"),
        format!("codex_cli_rs/{pinned} (Ubuntu 24.4.0; x86_64) xterm-256color (sage; 0.1.0)"),
        format!("codex_cli_rs/{pinned} (Windows 11.0.26100; aarch64) WindowsTerminal"),
        format!("sage/{pinned}"),
    ] {
        let mut result = observed_initialize(&reported);
        assert!(observed_initialize_accepted(&result), "refused {reported}");
        result.insert("platformFamily".into(), json!("unix"));
        result.insert("platformOs".into(), json!("freebsd"));
        result.insert("futureField".into(), json!({"nested": true}));
        assert!(observed_initialize_accepted(&result), "refused {reported}");
    }
}

#[test]
fn an_observed_codex_user_agent_must_name_the_admitted_build() {
    let pinned = PINNED_CODEX_VERSION;
    for refused in [
        "Codex Desktop/0.146.0 (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)".to_owned(),
        format!("/{pinned} (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)"),
        format!("Codex Desktop {pinned} (Windows 10.0.26200; x86_64)"),
        "codex_cli_rs/unknown (Mac OS 15.1.0; arm64)".to_owned(),
        format!("codex_cli_rs/{pinned} (Mac OS 15.1.0; arm64)\nforged"),
        format!("codex_cli_rs/{pinned}.5 (Mac OS 15.1.0; arm64)"),
        format!("codex_cli_rs/{pinned}-alpha (Mac OS 15.1.0; arm64)"),
        String::new(),
    ] {
        assert!(
            !observed_initialize_accepted(&observed_initialize(&refused)),
            "accepted {refused:?}"
        );
    }
    let mut relative_home = observed_initialize(&user_agent("sage", "dumb"));
    relative_home.insert("codexHome".into(), json!(".codex"));
    assert!(!observed_initialize_accepted(&relative_home));
    let mut missing_home = observed_initialize(&user_agent("sage", "dumb"));
    missing_home.remove("codexHome");
    assert!(!observed_initialize_accepted(&missing_home));
}

#[test]
fn only_one_turn_start_can_be_pending_or_active_and_failed_egress_rolls_back() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-one");
    let prompt = Prompt::new("prompt", "second").unwrap();
    let client = RequiredText::new("client", "client-two").unwrap();
    assert!(matches!(
        adapter.prompt(3, &prompt, &client),
        Err(AdapterError::TurnAlreadyActive)
    ));
    adapter.reject_before_write(2).unwrap();
    adapter.prompt(3, &prompt, &client).unwrap();

    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    assert!(matches!(
        adapter.prompt(4, &prompt, &client),
        Err(AdapterError::TurnAlreadyActive)
    ));
}

#[test]
fn structured_turn_plan_preserves_step_states_without_a_tool_row() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-plan");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let update = json!({"method":"turn/plan/updated","params":{
        "threadId":"thread-1","turnId":"turn-1","plan":[
            {"step":"Inspect","status":"completed"},
            {"step":"Patch","status":"inProgress"}
        ]
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&update).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(events.as_slice(), [IncomingEvent::Item {
        payload: NormalizedPayload::PlanEntries { entries }, tool_state: None, ..
    }] if entries.as_slice().len() == 2
        && entries.as_slice()[0].state == sage_acp_protocol::intent::NormalizedPlanState::Completed
        && entries.as_slice()[1].state == sage_acp_protocol::intent::NormalizedPlanState::InProgress));
}

#[test]
fn pinned_error_notification_validates_identity_and_preserves_retryability() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-error");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();

    let error = |thread: &str, turn: &str| {
        json!({"method":"error","params":{
            "threadId":thread,
            "turnId":turn,
            "willRetry":true,
            "error":{"message":"retrying error"}
        }})
    };
    let IngressDisposition::Events(events) = adapter
        .ingest(
            &serde_json::to_vec(&error("thread-1", "turn-1")).unwrap(),
            &Mapper,
        )
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        events.as_slice(),
        [IncomingEvent::Error(NormalizedPayload::Error {
            kind: None,
            code,
            message,
            retryable: true,
        })] if code.as_str() == "codex" && message.as_str() == "retrying error"
    ));

    for foreign in [
        error("foreign-thread", "turn-1"),
        error("thread-1", "foreign-turn"),
    ] {
        assert!(matches!(
            adapter.ingest(&serde_json::to_vec(&foreign).unwrap(), &Mapper),
            Err(AdapterError::Ingress(IngressError::Identity))
        ));
    }
    let delta = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":"still active"
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&delta).unwrap(), &Mapper),
        Ok(IngressDisposition::Events(_))
    ));
}

#[test]
fn malformed_pinned_error_notifications_fail_closed() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-error-malformed");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();

    for params in [
        json!({"threadId":"thread-1","turnId":"turn-1","willRetry":true}),
        json!({"threadId":"thread-1","turnId":"turn-1","willRetry":true,"error":{}}),
        json!({"threadId":"thread-1","turnId":"turn-1","willRetry":true,"error":{"message":false}}),
        json!({"threadId":"thread-1","turnId":"turn-1","error":{"message":"missing retry"}}),
        json!({"threadId":"thread-1","turnId":"turn-1","willRetry":"true","error":{"message":"wrong retry"}}),
    ] {
        let frame = json!({"method":"error","params":params});
        assert!(matches!(
            adapter.ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper),
            Err(AdapterError::Ingress(IngressError::Malformed))
        ));
    }
    let delta = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":"still active"
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&delta).unwrap(), &Mapper),
        Ok(IngressDisposition::Events(_))
    ));
}

#[test]
fn notification_first_turn_start_error_fails_active_turn_or_is_late() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-notification-first");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let response_error = br#"{"id":2,"error":{"message":"start rejected"}}"#;
    let IngressDisposition::Events(events) = adapter.ingest(response_error, &Mapper).unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        events.as_slice(),
        [
            IncomingEvent::Error(_),
            IncomingEvent::Turn {
                state: TurnState::Failed,
                ..
            }
        ]
    ));
    assert!(matches!(
        adapter.ingest(response_error, &Mapper),
        Err(AdapterError::Ingress(IngressError::Uncorrelated))
    ));

    arm_turn(&mut adapter, 3, "client-terminal-first");
    let next_started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-2","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&next_started).unwrap(), &Mapper)
        .unwrap();
    let completed = json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":"turn-2","status":"failed"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&completed).unwrap(), &Mapper)
        .unwrap();
    assert_eq!(
        adapter
            .ingest(br#"{"id":3,"error":{"message":"late rejection"}}"#, &Mapper)
            .unwrap(),
        IngressDisposition::DuplicateTerminal
    );
}

#[test]
fn response_first_turn_start_rejects_previous_terminal_without_corrupting_correlations() {
    let mut adapter = adapter();
    ready(&mut adapter);

    arm_turn(&mut adapter, 2, "client-delayed-response");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let completed = json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&completed).unwrap(), &Mapper)
        .unwrap();

    arm_turn(&mut adapter, 3, "client-new-response-first");
    assert!(matches!(
        adapter.ingest(
            br#"{"id":3,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}"#,
            &Mapper,
        ),
        Err(AdapterError::Ingress(IngressError::Identity))
    ));
    assert_eq!(adapter.pending_kind(2), Some(RequestKind::TurnStart));
    assert_eq!(adapter.pending_kind(3), Some(RequestKind::TurnStart));

    assert_eq!(
        adapter
            .ingest(
                br#"{"id":2,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}"#,
                &Mapper,
            )
            .unwrap(),
        IngressDisposition::DuplicateTerminal
    );
    assert!(matches!(
        adapter
            .ingest(
                br#"{"id":3,"result":{"turn":{"id":"turn-2","status":"inProgress"}}}"#,
                &Mapper,
            )
            .unwrap(),
        IngressDisposition::Events(_)
    ));
}

#[test]
fn delayed_turn_start_response_stays_terminal_after_tombstone_eviction() {
    let mut adapter = adapter();
    ready(&mut adapter);
    let started = |turn: &str| {
        json!({"method":"turn/started","params":{
            "threadId":"thread-1","turn":{"id":turn,"status":"inProgress"}
        }})
    };
    let completed = |turn: &str| {
        json!({"method":"turn/completed","params":{
            "threadId":"thread-1","turn":{"id":turn,"status":"completed"}
        }})
    };

    arm_turn(&mut adapter, 2, "client-delayed-oldest");
    for frame in [started("turn-1"), completed("turn-1")] {
        adapter
            .ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper)
            .unwrap();
    }

    for (request_id, turn_id) in [(3, "turn-2"), (4, "turn-3")] {
        arm_turn(&mut adapter, request_id, &format!("client-{turn_id}"));
        adapter
            .ingest(&serde_json::to_vec(&started(turn_id)).unwrap(), &Mapper)
            .unwrap();
        let response = json!({
            "id": request_id,
            "result": {"turn":{"id":turn_id,"status":"inProgress"}}
        });
        assert_eq!(
            adapter
                .ingest(&serde_json::to_vec(&response).unwrap(), &Mapper)
                .unwrap(),
            IngressDisposition::IgnoredLate
        );
        adapter
            .ingest(&serde_json::to_vec(&completed(turn_id)).unwrap(), &Mapper)
            .unwrap();
    }

    assert_eq!(
        adapter
            .ingest(
                br#"{"id":2,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}"#,
                &Mapper,
            )
            .unwrap(),
        IngressDisposition::DuplicateTerminal
    );
}

#[test]
fn pinned_lifecycle_stream_normalizes_and_late_delta_is_ignored() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-fixture");
    let frames: Vec<Value> = serde_json::from_slice(include_bytes!(
        "../../../../testdata/acp/codex/pinned-events.json"
    ))
    .unwrap();
    for frame in &frames {
        let encoded = serde_json::to_vec(frame).unwrap();
        adapter.ingest(&encoded, &Mapper).unwrap();
    }
    let duplicate = serde_json::to_vec(&frames[3]).unwrap();
    assert_eq!(
        adapter.ingest(&duplicate, &Mapper).unwrap(),
        IngressDisposition::DuplicateTerminal
    );
    let late = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":"late"
    }});
    assert_eq!(
        adapter
            .ingest(&serde_json::to_vec(&late).unwrap(), &Mapper)
            .unwrap(),
        IngressDisposition::IgnoredLate
    );
    let late_item = json!({"method":"item/started","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{"type":"agentMessage","id":"late-item","text":"late"}
    }});
    assert_eq!(
        adapter
            .ingest(&serde_json::to_vec(&late_item).unwrap(), &Mapper)
            .unwrap(),
        IngressDisposition::IgnoredLate
    );
}

#[test]
fn item_terminal_identity_is_turn_scoped_and_retains_one_previous_tombstone() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-turn-one");
    let started = |turn: &str| {
        json!({"method":"turn/started","params":{
            "threadId":"thread-1","turn":{"id":turn,"status":"inProgress"}
        }})
    };
    let item = |turn: &str, text: &str| {
        json!({"method":"item/completed","params":{
            "threadId":"thread-1","turnId":turn,
            "item":{"type":"agentMessage","id":"reused-item","text":text}
        }})
    };
    let complete = |turn: &str| {
        json!({"method":"turn/completed","params":{
            "threadId":"thread-1","turn":{"id":turn,"status":"completed"}
        }})
    };

    adapter
        .ingest(&serde_json::to_vec(&started("turn-1")).unwrap(), &Mapper)
        .unwrap();
    adapter
        .ingest(
            br#"{"id":2,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}"#,
            &Mapper,
        )
        .unwrap();
    for frame in [item("turn-1", "one"), complete("turn-1")] {
        adapter
            .ingest(&serde_json::to_vec(&frame).unwrap(), &Mapper)
            .unwrap();
    }
    arm_turn(&mut adapter, 3, "client-turn-two");
    adapter
        .ingest(&serde_json::to_vec(&started("turn-2")).unwrap(), &Mapper)
        .unwrap();
    let second = adapter
        .ingest(
            &serde_json::to_vec(&item("turn-2", "two")).unwrap(),
            &Mapper,
        )
        .unwrap();
    let IngressDisposition::Events(events) = second else {
        panic!()
    };
    let IncomingEvent::Item { id, .. } = &events[0] else {
        panic!()
    };
    assert_eq!(id.turn_id.as_ref().unwrap().as_str(), "turn-2");
    assert_eq!(
        id.turn_client_message_id.as_ref().unwrap().as_str(),
        "client-turn-two"
    );

    let late_old = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"old-new-item","delta":"late"
    }});
    assert_eq!(
        adapter
            .ingest(&serde_json::to_vec(&late_old).unwrap(), &Mapper)
            .unwrap(),
        IngressDisposition::IgnoredLate
    );
    assert_eq!(
        adapter
            .ingest(
                &serde_json::to_vec(&item("turn-1", "one")).unwrap(),
                &Mapper
            )
            .unwrap(),
        IngressDisposition::DuplicateTerminal
    );
}

#[test]
fn turn_completed_keeps_the_active_turn_correlation() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-completed-scope");
    adapter
        .ingest(
            &serde_json::to_vec(&json!({"method":"turn/started","params":{
                "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
            }}))
            .unwrap(),
            &Mapper,
        )
        .unwrap();
    let completed = adapter
        .ingest(
            &serde_json::to_vec(&json!({"method":"turn/completed","params":{
                "threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}
            }}))
            .unwrap(),
            &Mapper,
        )
        .unwrap();
    let IngressDisposition::Events(events) = completed else {
        panic!("completed turn must emit events")
    };
    let IncomingEvent::Turn { id, state } = &events[0] else {
        panic!("completed turn must emit a Turn event")
    };
    assert_eq!(*state, TurnState::Completed);
    assert_eq!(id.turn_id.as_ref().unwrap().as_str(), "turn-1");
    assert_eq!(
        id.turn_client_message_id.as_ref().unwrap().as_str(),
        "client-completed-scope"
    );
}

#[test]
fn conflicting_terminal_and_foreign_scope_fail_closed() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-conflict");
    let started = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let overlapping = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-2","status":"inProgress"}}});
    assert!(
        adapter
            .ingest(&serde_json::to_vec(&overlapping).unwrap(), &Mapper)
            .is_err()
    );
    let complete = |status: &str| json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":status}}});
    adapter
        .ingest(
            &serde_json::to_vec(&complete("completed")).unwrap(),
            &Mapper,
        )
        .unwrap();
    assert!(
        adapter
            .ingest(&serde_json::to_vec(&complete("failed")).unwrap(), &Mapper)
            .is_err()
    );
    let foreign = json!({"method":"item/started","params":{"threadId":"foreign","turnId":"turn-1","item":{"type":"agentMessage","id":"item","text":"x"}}});
    assert!(
        adapter
            .ingest(&serde_json::to_vec(&foreign).unwrap(), &Mapper)
            .is_err()
    );
}

#[test]
fn turn_started_rejection_diagnostic_classifies_only_safe_adapter_state() {
    use super::state::TurnStartedRejection;

    let mut foreign_thread = adapter();
    ready(&mut foreign_thread);
    assert_eq!(
        TurnStartedRejection::from_adapter_error(
            &foreign_thread.expect_thread("foreign-thread").unwrap_err()
        ),
        TurnStartedRejection::ForeignThread
    );

    let mut overlapping_turn = adapter();
    ready(&mut overlapping_turn);
    arm_turn(&mut overlapping_turn, 2, "client-overlapping");
    overlapping_turn
        .observe_turn_started("turn-1")
        .expect("first turn starts");
    // While a Turn runs, another one is not announced as Codex's own: it
    // stays the identity conflict it was before.
    assert_eq!(
        overlapping_turn.announce_native_turn("turn-2").unwrap(),
        None
    );
    assert_eq!(
        TurnStartedRejection::from_adapter_error(
            &overlapping_turn.observe_turn_started("turn-2").unwrap_err()
        ),
        TurnStartedRejection::OverlappingTurn
    );

    // Idle and bound, a Turn Codex starts on its own is announced on the
    // thread's session identity; a second one before Sage opens the first,
    // or one while a Sage turn start is unanswered, is not.
    let mut native = adapter();
    ready(&mut native);
    let announced = native
        .announce_native_turn("native-turn")
        .unwrap()
        .expect("an idle bound thread announces Codex's own Turn");
    assert_eq!(announced.kind, super::state::ExternalKind::Session);
    assert_eq!(announced.external_id.as_str(), "thread-1");
    assert_eq!(
        TurnStartedRejection::from_adapter_error(
            &native
                .announce_native_turn("second-native-turn")
                .unwrap_err()
        ),
        TurnStartedRejection::OverlappingTurn
    );
    let mut correlating = adapter();
    ready(&mut correlating);
    arm_turn(&mut correlating, 2, "client-pending");
    assert_eq!(correlating.announce_native_turn("turn-1").unwrap(), None);
    assert_eq!(
        TurnStartedRejection::ForeignThread.as_str(),
        "foreignThread"
    );
    assert_eq!(
        TurnStartedRejection::OverlappingTurn.as_str(),
        "overlappingTurn"
    );
    assert_eq!(
        TurnStartedRejection::MissingCorrelation.as_str(),
        "missingCorrelation"
    );
}

#[test]
fn permission_request_produces_only_a_decline_and_no_raw_authority() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter
        .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
        .unwrap();
    let request = json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1",
        "command":"dangerous secret command","cwd":"C:\\Users\\secret"
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    let IncomingEvent::Permission {
        payload, denial, ..
    } = &events[0]
    else {
        panic!()
    };
    assert!(matches!(
        payload,
        NormalizedPayload::PermissionRequest { .. }
    ));
    assert_eq!(
        serde_json::to_value(payload).unwrap()["payload"]["offeredOptionKinds"],
        json!(["allow_once", "allow_always", "reject_once"])
    );
    let response: Value = serde_json::from_slice(&denial.bytes).unwrap();
    assert_eq!(response["result"]["decision"], "decline");
    assert!(
        !serde_json::to_string(payload)
            .unwrap()
            .contains("dangerous")
    );
    assert!(!serde_json::to_string(payload).unwrap().contains("Users"));

    assert_eq!(
        adapter
            .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
            .unwrap(),
        IngressDisposition::DuplicateServerRequest { denial: None }
    );

    for state in [
        ServerRequestState::DeclinePending,
        ServerRequestState::DeclineCommitted,
        ServerRequestState::ResponseQueued,
        ServerRequestState::ResolvedDeclined,
    ] {
        adapter
            .advance_permission("string:approval-1", state)
            .unwrap();
    }
    let duplicate = adapter
        .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
        .unwrap();
    assert!(matches!(
        duplicate,
        IngressDisposition::DuplicateServerRequest { denial: Some(bytes) }
            if serde_json::from_slice::<Value>(&bytes).unwrap()["result"]["decision"] == "decline"
    ));

    let conflicting = json!({"id":"approval-1","method":"item/fileChange/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-2"
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&conflicting).unwrap(), &Mapper),
        Err(AdapterError::Ingress(
            IngressError::PermissionTeardownRequired
        ))
    ));
}

#[test]
fn a_chosen_always_scope_answers_codex_with_its_own_decision() {
    use sage_acp_protocol::{contract::SafeText, permissions::PermissionDecision};
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter
        .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
        .unwrap();
    let request = json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1",
        "command":"cargo test --secret-flag","proposedExecpolicyAmendment":["cargo","test"]
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    let IncomingEvent::Permission { payload, .. } = &events[0] else {
        panic!()
    };
    let projected = serde_json::to_value(payload).unwrap();
    assert_eq!(
        projected["payload"]["alwaysAllowScopes"],
        json!([
            {"id":"session","label":"Yes, and don't ask again this session"},
            {"id":"execpolicy","label":"Yes, and always allow commands that start like this one"}
        ])
    );
    assert!(!projected.to_string().contains("cargo"));
    assert!(projected["payload"].get("acceptsDenyReason").is_none());
    let (_, bytes, _) = adapter
        .resolve_pending_permission(
            "string:approval-1",
            &PermissionDecision::AllowAlways(Some(SafeText::new("scope", "execpolicy").unwrap())),
        )
        .unwrap()
        .expect("allow reply");
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        reply,
        json!({"id":"approval-1","result":{"decision":{
            "acceptWithExecpolicyAmendment":{"execpolicy_amendment":["cargo","test"]}}}})
    );
}

#[test]
fn command_approval_receipt_never_projects_untrusted_command_text() {
    for (index, command) in [
        "API_KEY=hunter2",
        "MY_SECRET=hunter2",
        "--auth-token=abc123",
        "--password abc123",
        "Bearer abc123",
        "Basic abc123",
        "sk-abc123",
        "ghp_abc123",
        "xoxb-abc123",
        "https://user:pass@example.com/",
        "$env:API_KEY='hunter2'",
        "Get-\u{202e}Content",
    ]
    .into_iter()
    .enumerate()
    {
        let mut adapter = adapter();
        ready(&mut adapter);
        arm_turn(&mut adapter, 2, "client-permission");
        let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
        adapter
            .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
            .unwrap();
        let request = json!({"id":format!("approval-{index}"),"method":"item/commandExecution/requestApproval","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","command":command
        }});
        let IngressDisposition::Events(events) = adapter
            .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
            .unwrap()
        else {
            panic!("events")
        };
        let IncomingEvent::Permission {
            payload: NormalizedPayload::PermissionRequest { summary, .. },
            ..
        } = &events[0]
        else {
            panic!("permission")
        };
        assert_eq!(summary.as_str(), "Run a command", "{command}");
    }
}

#[test]
fn command_approval_carries_codex_reason_sanitized_and_only_when_given() {
    for (index, (reason, expected)) in [
        (
            Some("May I retry the network check outside the sandbox?"),
            Some("May I retry the network check outside the sandbox?"),
        ),
        (
            Some("Use sk-abc123 to call it"),
            Some("Use [redacted] to call it"),
        ),
        (Some("   "), None),
        (None, None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut adapter = adapter();
        ready(&mut adapter);
        arm_turn(&mut adapter, 2, "client-permission");
        let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
        adapter
            .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
            .unwrap();
        let mut params = json!({
            "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","command":"curl.exe -s"
        });
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        let request = json!({"id":format!("approval-{index}"),"method":"item/commandExecution/requestApproval","params":params});
        let IngressDisposition::Events(events) = adapter
            .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
            .unwrap()
        else {
            panic!("events")
        };
        let IncomingEvent::Permission {
            payload:
                NormalizedPayload::PermissionRequest {
                    summary,
                    reason: projected,
                    category,
                    ..
                },
            ..
        } = &events[0]
        else {
            panic!("permission")
        };
        assert_eq!(summary.as_str(), "Run a command");
        assert_eq!(*category, sage_acp_protocol::intent::ToolCategory::Execute);
        assert_eq!(projected.as_ref().map(|value| value.as_str()), expected);
    }
}

#[test]
fn unresolved_permission_requests_are_bounded_at_exact_and_plus_one() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission-cap");
    let turn = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
        .unwrap();
    for index in 0..sage_core::limits::LIMITS.queues.server_requests_per_session {
        let request = json!({"id":format!("approval-{index}"),
        "method":"item/commandExecution/requestApproval","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":format!("item-{index}")
        }});
        assert!(matches!(
            adapter
                .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
                .unwrap(),
            IngressDisposition::Events(_)
        ));
    }
    let over = json!({"id":"approval-over",
    "method":"item/commandExecution/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-over"
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&over).unwrap(), &Mapper),
        Err(AdapterError::Ingress(
            IngressError::PermissionTeardownRequired
        ))
    ));
}

#[test]
fn paths_and_secrets_are_redacted_and_file_paths_require_native_mapping() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-redaction");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter
        .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
        .unwrap();
    let delta = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1",
        "delta":"read C:\\Users\\secret\\token and Bearer abc"
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&delta).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    let IncomingEvent::Item {
        payload: NormalizedPayload::Text { text },
        update_mode: ItemUpdateMode::Append,
        ..
    } = &events[0]
    else {
        panic!()
    };
    assert_eq!(
        text.as_str(),
        r"read C:\Users\secret\token and Bearer abc",
        "a delta reaches the runtime as sent, which redacts the assembled text"
    );

    let spaced = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-2",
        "delta":"  keep\t(C:\\Users\\private\\x) `/home/private/x` file:///C:/private/x\n"
    }});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&spaced).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    let IncomingEvent::Item {
        payload: NormalizedPayload::Text { text },
        ..
    } = &events[0]
    else {
        panic!()
    };
    assert!(text.as_str().starts_with("  keep\t"));
    assert!(text.as_str().ends_with('\n'));
    assert!(
        text.as_str()
            .contains(r"(C:\Users\private\x) `/home/private/x` file:///C:/private/x")
    );

    let unknown = json!({"method":"`C:\\Users\\private\\method`","params":{}});
    let (disposition, captured) =
        capture_diagnostics(|| adapter.ingest(&serde_json::to_vec(&unknown).unwrap(), &Mapper));
    assert!(matches!(disposition, Ok(IngressDisposition::IgnoredLate)));
    assert!(captured.contains(UNPROJECTED_DIAGNOSTIC));
    assert!(captured.contains("[path]"));
    assert!(!captured.contains("private"));

    let file = json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{
        "type":"fileChange","id":"file-1","status":"completed","changes":[{"path":"C:\\foreign\\x.rs","kind":{"type":"update"},"diff":"secret"}]
    }}});
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&file).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        &events[0],
        IncomingEvent::Item {
            payload: NormalizedPayload::ToolCall { label, locations, .. },
            ..
        } if label.as_str() == "Edited file" && matches!(
            locations.as_slice(),
            [sage_acp_protocol::intent::SafeResourceLocation::Unavailable {
                reason: sage_acp_protocol::intent::UnavailableResourceReason::Foreign,
                ..
            }]
        )
    ));
    assert!(matches!(
        &events[1],
        IncomingEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                resource: sage_acp_protocol::intent::SafeResourceLocation::Unavailable {
                    reason: sage_acp_protocol::intent::UnavailableResourceReason::Foreign,
                    ..
                },
                summary,
                ..
            },
            ..
        } if !summary.as_str().contains("secret")
    ));
}

#[test]
fn malformed_oversized_and_unknown_inputs_are_bounded() {
    let mut adapter = adapter();
    assert!(adapter.ingest(b"{", &Mapper).is_err());
    assert!(adapter.ingest(&vec![b'x'; 1_048_577], &Mapper).is_err());
    let unknown = json!({"method":"future/event","params":{}});
    let (disposition, captured) =
        capture_diagnostics(|| adapter.ingest(&serde_json::to_vec(&unknown).unwrap(), &Mapper));
    assert!(matches!(disposition, Ok(IngressDisposition::IgnoredLate)));
    assert!(captured.contains(UNPROJECTED_DIAGNOSTIC));
}

#[test]
fn known_status_updates_and_user_echoes_do_not_create_unsupported_transcript_items() {
    let mut adapter = adapter();
    for method in [
        "account/updated",
        "account/rateLimits/updated",
        "skills/changed",
    ] {
        let account = json!({"method":method,"params":{"account":"ignored"}});
        assert!(matches!(
            adapter.ingest(&serde_json::to_vec(&account).unwrap(), &Mapper),
            Ok(IngressDisposition::IgnoredLate)
        ));
    }

    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-user-echo");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    for method in ["item/started", "item/completed"] {
        let echo = json!({"method":method,"params":{
            "threadId":"thread-1","turnId":"turn-1","item":{
                "type":"userMessage","id":"echo-1","text":"already local"
            }
        }});
        assert!(matches!(
            adapter.ingest(&serde_json::to_vec(&echo).unwrap(), &Mapper),
            Ok(IngressDisposition::Events(events)) if events.is_empty()
        ));
    }
}

#[test]
fn a_spoofed_dynamic_tool_call_requires_runtime_teardown() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-unsupported");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter
        .ingest(&serde_json::to_vec(&turn).unwrap(), &Mapper)
        .unwrap();
    let request = json!({"id":"unsafe-1","method":"item/tool/call","params":{
        "threadId":"thread-1","turnId":"turn-1","callId":"call-1","tool":"_sage/browse",
        "arguments":{"url":"http://127.0.0.1:1/"}
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&request).unwrap(), &Mapper),
        Err(AdapterError::Ingress(
            IngressError::UnsupportedServerRequest
        ))
    ));
}

#[test]
fn codex_dynamic_browse_call_returns_only_admitted_loopback_text() {
    let mut candidate = adapter();
    ready(&mut candidate);
    arm_turn(&mut candidate, 2, "client-dynamic-browse");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    candidate
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let request = json!({"id":"browse-request-1","method":"item/tool/call","params":{
        "threadId":"thread-1","turnId":"turn-1","callId":"browse-call-1",
        "tool":"sage_browse","arguments":{"url":"http://127.0.0.1:43124/proof"}
    }});
    let IngressDisposition::Events(events) = candidate
        .ingest(&serde_json::to_vec(&request).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    let [IncomingEvent::HostToolReply { bytes }] = events.as_slice() else {
        panic!()
    };
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap(),
        json!({"id":"browse-request-1","result":{
            "success":true,
            "contentItems":[{"type":"inputText","text":"http://127.0.0.1:43124/proof"}]
        }})
    );

    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-dynamic-browse-foreign");
    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &Mapper)
        .unwrap();
    let foreign = json!({"id":"browse-request-2","method":"item/tool/call","params":{
        "threadId":"thread-1","turnId":"turn-1","callId":"browse-call-2",
        "tool":"sage_browse","arguments":{"url":"https://example.com/"}
    }});
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&foreign).unwrap(), &Mapper),
        Err(AdapterError::Ingress(IngressError::Malformed))
    ));
}

mod p01_tests;

#[test]
fn all_outgoing_lifecycle_methods_are_exact_and_bounded() {
    let mut candidate = adapter();
    let root = candidate.project_root(r"C:\repo".into()).unwrap();
    let external = ExternalId::new("external", "thread-1").unwrap();
    let initialize = candidate.initialize(1).unwrap();
    let initialize_value = serde_json::from_slice::<Value>(&initialize.bytes).unwrap();
    assert_eq!(initialize_value["method"], "initialize");
    assert_eq!(initialize_value["params"]["clientInfo"]["name"], "sage");
    assert_eq!(initialize_value["params"]["clientInfo"]["title"], "Sage");
    assert_eq!(
        initialize_value["params"]["clientInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        initialize_value["params"]["capabilities"],
        json!({
            "experimentalApi": true,
            "optOutNotificationMethods": ["turn/diff/updated", "item/fileChange/outputDelta"]
        })
    );
    assert!(!initialize.bytes.ends_with(b"\n"));
    candidate.ingest(&initialize_result(1), &Mapper).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&candidate.initialized().unwrap()).unwrap()["method"],
        "initialized"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(
            &candidate.resume(2, &external, &root, None).unwrap().bytes
        )
        .unwrap()["method"],
        "thread/resume"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&candidate.read(3, &external).unwrap().bytes).unwrap()["method"],
        "thread/read"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&candidate.models(4, None).unwrap().bytes).unwrap()["method"],
        "model/list"
    );
    let model_response = br#"{"id":4,"result":{"data":[{"id":"gpt-5","displayName":"GPT-5","isDefault":true}],"nextCursor":"page-2"}}"#;
    let IngressDisposition::Events(model_events) =
        candidate.ingest(model_response, &Mapper).unwrap()
    else {
        panic!()
    };
    let IncomingEvent::Models {
        models,
        next_cursor,
    } = &model_events[0]
    else {
        panic!()
    };
    assert_eq!(models.len(), 1);
    assert_eq!(next_cursor.as_ref().unwrap().as_str(), "page-2");
    let cursor = RequiredText::new("cursor", "page-2").unwrap();
    let next_page = candidate.models(5, Some(&cursor)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&next_page.bytes).unwrap()["params"]["cursor"],
        "page-2"
    );

    let mut active = adapter();
    ready(&mut active);
    let prompt = Prompt::new("prompt", "hello").unwrap();
    let client = RequiredText::new("client", "client-1").unwrap();
    let request = active.prompt(2, &prompt, &client).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&request.bytes).unwrap()["method"],
        "turn/start"
    );
    let response = br#"{"id":2,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}"#;
    active.ingest(response, &Mapper).unwrap();
    let usage = json!({"method":"thread/tokenUsage/updated","params":{
        "threadId":"thread-1","turnId":"turn-1","tokenUsage":{
            "total":{"inputTokens":10,"outputTokens":4},
            "last":{"inputTokens":3,"outputTokens":2},
            "modelContextWindow":272000
        }
    }});
    let IngressDisposition::Events(usage_events) = active
        .ingest(&serde_json::to_vec(&usage).unwrap(), &Mapper)
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        &usage_events[0],
        IncomingEvent::Usage {
            payload: NormalizedPayload::Usage {
                input_tokens: 3,
                output_tokens: 2,
                context_window: Some(272_000),
            },
            ..
        }
    ));
    assert_eq!(
        serde_json::from_slice::<Value>(&active.cancel(3).unwrap().bytes).unwrap()["method"],
        "turn/interrupt"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&active.close(4).unwrap().bytes).unwrap()["method"],
        "thread/unsubscribe"
    );
}

#[test]
fn codex_turns_and_steers_carry_attached_files_in_their_text_input() {
    use super::request::OutgoingRequest;
    use crate::acp::service::prompt_files::{Resource, Resources};
    let mut prompt = crate::acp::transcript_quote::Prompt::new("prompt", "Review").unwrap();
    prompt.resources = Resources(std::sync::Arc::new(vec![Resource {
        id: "res-1".into(),
        name: "notes.md".into(),
        bytes: b"# Notes".to_vec(),
    }]));
    let thread = sage_acp_protocol::contract::RequiredText::new("threadId", "thread-1").unwrap();
    let client = sage_acp_protocol::contract::RequiredText::new("client", "client-1").unwrap();
    let turn = sage_acp_protocol::contract::RequiredText::new("turnId", "turn-1").unwrap();
    let expected = "Review\n\n<context name=\"notes.md\">\n# Notes\n</context>";
    for request in [
        OutgoingRequest::turn_start(1, &thread, &prompt, &client).unwrap(),
        OutgoingRequest::steer(2, &thread, &turn, &prompt, &client).unwrap(),
    ] {
        let value: serde_json::Value = serde_json::from_slice(&request.bytes).unwrap();
        assert_eq!(
            value["params"]["input"],
            serde_json::json!([{"type": "text", "text": expected}])
        );
    }
}

#[test]
fn goals_require_schema_proof_or_the_curated_pin() {
    use crate::acp::bindings::characterisation::Characterisation::{
        Characterised, NewerThanTested, Uncharacterised,
    };
    for (version_line, characterisation, supported) in [
        (version_line("codex-cli"), Characterised, true),
        ("codex-cli 0.167.1".to_owned(), Characterised, true),
        ("codex-cli 0.170.0".to_owned(), Characterised, true),
        ("codex-cli 99.0.0".to_owned(), NewerThanTested, false),
        ("codex-cli 0.1.0".to_owned(), Uncharacterised, false),
    ] {
        let mut observed = adapter();
        negotiate(&mut observed);
        observed.observe_build_for_test(&version_line, characterisation);
        assert_eq!(observed.goal_supported(), supported, "{version_line}");
    }
    let mut curated = adapter();
    negotiate(&mut curated);
    assert!(curated.goal_supported());
}
