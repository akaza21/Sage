use crate::test_identity::{MANAGED_CODEX_HOME, user_agent};
use serde_json::{Value, json};

use super::*;
#[cfg(windows)]
use crate::CodexProjectRootAuthority;
use crate::Platform;
use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, HarnessAdapter,
    IncrementalFrameDecoder, Prompt, test_support::FixedMapper, test_support::json_frame,
    test_support::prompt_command,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
#[cfg(windows)]
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::TurnState,
    permissions::PermissionDecision,
};
#[cfg(windows)]
use sage_project::ProjectRootAuthority;

const MAPPER: FixedMapper = FixedMapper::new(r"C:\repo\src\lib.rs", "root-runtime", "src/lib.rs");

trait Feed {
    fn feed(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError>;

    #[track_caller]
    fn feed_ok(&mut self, value: Value) -> AdapterBatch {
        self.feed(value).unwrap()
    }
}

impl<T: HarnessAdapter> Feed for T {
    fn feed(&mut self, value: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest(&json_frame(&value), &MAPPER)
    }
}

fn prompt(text: &str, client_message_id: &str) -> AdapterCommand {
    prompt_command(text, client_message_id, SessionAccessMode::ReadOnly)
}

fn new_session() -> AdapterCommand {
    AdapterCommand::NewSession {
        native_root: r"C:\repo".into(),
        model: None,
    }
}

fn fixture_runtime() -> CodexRuntime {
    CodexRuntime::fixture(Platform::WindowsX86_64)
}

#[cfg(windows)]
fn launch_root() -> CodexProjectRootAuthority {
    CodexProjectRootAuthority::for_test(
        ProjectRootAuthority::for_test(
            SageProjectId::parse("project-codex-launch").unwrap(),
            ProjectGeneration::ZERO,
            SageRootId::parse("root-codex-launch").unwrap(),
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

fn sent(egress: &AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).unwrap()
}

fn request_id(egress: &AdapterEgress) -> u64 {
    sent(egress)["id"].as_u64().unwrap()
}

fn initialize(runtime: &mut CodexRuntime) {
    let egress = runtime.command(AdapterCommand::Initialize).unwrap();
    let batch = runtime.feed_ok(json!({"id":request_id(&egress),"result":{
        "userAgent":user_agent("sage", "unknown"),"codexHome":MANAGED_CODEX_HOME,
        "platformFamily":"windows","platformOs":"windows"
    }}));
    assert!(matches!(batch.events(), [AdapterEvent::Initialized { .. }]));
    let [initialized] = batch.egress() else {
        panic!("one initialized notification");
    };
    assert!(!initialized.token().is_mandatory());
    for token in [egress.token(), initialized.token()] {
        runtime
            .resolve_egress(token.clone(), EgressResolution::Queued)
            .unwrap();
    }
}

fn ready(runtime: &mut CodexRuntime) {
    initialize(runtime);
    let egress = runtime.command(new_session()).expect("new session");
    let config = &sent(&egress)["params"]["config"];
    assert_eq!(config["tools.update_plan.enabled"], true);
    let id = request_id(&egress);
    runtime.feed_ok(json!({"id":id,"result":{"thread":{"id":"thread-1"}}}));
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
    runtime.feed_ok(json!({"id":id,"result":{"turn":{"id":"turn-1"}}}));
    runtime.feed_ok(turn_started("turn-1"));
}

fn active_runtime() -> CodexRuntime {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    running_turn(&mut runtime);
    runtime
}

fn turn_started(turn: &str) -> Value {
    json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":turn,"status":"inProgress"}
    }})
}

fn turn_completed(turn: &str, status: &str) -> Value {
    json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":turn,"status":status}
    }})
}

fn steer(text: &str, client_message_id: &str) -> AdapterCommand {
    AdapterCommand::Steer {
        prompt: Prompt::new("prompt", text).unwrap(),
        client_message_id: RequiredText::new("client", client_message_id).unwrap(),
    }
}

#[test]
fn steer_targets_only_the_active_codex_turn() {
    let mut runtime = active_runtime();
    let steering = runtime
        .command(steer("Change direction", "steer-1"))
        .unwrap();
    assert_eq!(
        sent(&steering),
        json!({"id":request_id(&steering),"method":"turn/steer","params":{
            "threadId":"thread-1","expectedTurnId":"turn-1",
            "clientUserMessageId":"steer-1",
            "input":[{"type":"text","text":"Change direction"}]
        }})
    );
    let rejected = runtime
        .command(steer("Rejected direction", "steer-2"))
        .unwrap();
    for (request, mut answer, taken) in [
        (steering, json!({"result":{"turnId":"turn-1"}}), true),
        (
            rejected,
            json!({"error":{"code":-32602,"message":"stale turn"}}),
            false,
        ),
    ] {
        answer["id"] = json!(request_id(&request));
        let batch = runtime.feed_ok(answer);
        assert!(
            batch.events().iter().any(|event| matches!(
                event,
                AdapterEvent::SteerResponse { request_id: id, accepted }
                    if *id == request_id(&request) && *accepted == taken
            )),
            "accepted: {taken}"
        );
    }
    runtime.feed_ok(turn_completed("turn-1", "completed"));
    assert!(runtime.command(steer("Too late", "steer-3")).is_err());
}

#[test]
fn prompt_and_interrupt_rpc_errors_emit_terminal_failure_without_replay() {
    let mut prompt_failed = fixture_runtime();
    ready(&mut prompt_failed);
    let turn = prompt_failed.command(prompt("Never replay", "failed-prompt"));
    let failure = json!({"id":request_id(&turn.unwrap()),"error":{"message":"rejected"}});
    assert!(turn_failed(&prompt_failed.feed_ok(failure)));
    assert!(prompt_failed.command(AdapterCommand::Cancel).is_err());

    let mut interrupt_failed = active_runtime();
    let cancel = interrupt_failed.command(AdapterCommand::Cancel).unwrap();
    let failure = json!({"id":request_id(&cancel),"error":{"message":"interrupt failed"}});
    assert!(turn_failed(&interrupt_failed.feed_ok(failure)));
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
    let expected_environment = binding.launch_environment();
    let working_directory = std::env::current_dir().unwrap().canonicalize().unwrap();
    let mut runtime = admitted_runtime(binding, 23, "session-launch-contract").unwrap();

    let spec = runtime.launch_spec().expect("admitted launch contract");

    assert_eq!(spec.runtime_epoch, 23);
    assert_eq!(spec.artifact.canonical_absolute_path, expected_entrypoint);
    assert_eq!(spec.artifact.sha256, expected_sha256);
    assert_eq!(spec.artifact.byte_len, expected_bytes);
    assert_eq!(spec.fixed_args.as_slice(), [OsStr::new("app-server")]);
    assert_eq!(spec.environment.as_slice(), expected_environment);
    assert_eq!(spec.project_root.as_path(), working_directory);
    assert_eq!(spec.required_guarantee, RequiredContainment::EnforcedTree);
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

#[test]
fn a_turn_streams_redacted_text_and_usage_and_ends_cancelled_after_a_stop() {
    let mut runtime = active_runtime();
    let text = runtime.feed_ok(message_delta(
        "message-1",
        r"read C:\Users\private\token with Bearer secret-value",
    ));
    let AdapterEvent::Item { payload, .. } = &text.events()[0] else {
        panic!("item event")
    };
    let shown = serde_json::to_string(payload).unwrap();
    assert!(shown.contains(r"read C:\\Users\\private\\token with"));
    assert!(!shown.contains("secret-value"));

    let usage = runtime.feed_ok(json!({"method":"thread/tokenUsage/updated","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "tokenUsage":{"last":{"inputTokens":8,"outputTokens":3}}
    }}));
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
    assert_eq!(sent(&cancel)["method"], "turn/interrupt");
    let acknowledged = runtime.feed_ok(json!({"id":request_id(&cancel),"result":{}}));
    assert!(matches!(
        acknowledged.events(),
        [AdapterEvent::Acknowledged]
    ));
    let terminal = runtime.feed_ok(turn_completed("turn-1", "interrupted"));
    assert!(matches!(
        terminal.events().last(),
        Some(AdapterEvent::Turn {
            state: TurnState::Cancelled,
            ..
        })
    ));
}

#[test]
fn a_command_of_a_retired_turn_is_ignored_and_a_new_turn_borrows_nothing_from_it() {
    let mut runtime = active_runtime();
    let command = |turn: &str, extra: Value| {
        let mut item = json!({"id":"command-1","type":"commandExecution","status":"inProgress"});
        let fields = item.as_object_mut().unwrap();
        fields.extend(extra.as_object().unwrap().clone());
        json!({"method":"item/started","params":{
            "threadId":"thread-1","turnId":turn,"item":item
        }})
    };
    runtime.feed_ok(command(
        "turn-1",
        json!({"aggregatedOutput":"turn one only"}),
    ));
    runtime.feed_ok(turn_completed("turn-1", "completed"));
    let late = runtime.feed_ok(command("turn-1", json!({})));
    assert!(matches!(late.events(), [AdapterEvent::IgnoredLate]));

    let next = runtime
        .command(prompt("Start a separate turn", "client-2"))
        .expect("next turn");
    runtime.feed_ok(json!({"id":request_id(&next),"result":{"turn":{"id":"turn-2"}}}));
    let next_item = runtime.feed_ok(command("turn-2", json!({})));
    let [
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall { output_summary, .. },
            ..
        },
    ] = next_item.events()
    else {
        panic!("one tool row")
    };
    assert!(output_summary.is_none(), "{output_summary:?}");
}

fn message_delta(item: &str, delta: &str) -> Value {
    json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":item,"delta":delta
    }})
}

fn streamed_views(runtime: &mut CodexRuntime, item: &str, deltas: &[&str]) -> Vec<String> {
    deltas
        .iter()
        .copied()
        .chain(["\n"])
        .map(|delta| {
            let batch = runtime.feed_ok(message_delta(item, delta));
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
    let mut runtime = active_runtime();
    let delta = "pw=1 ".repeat(5_000);
    for _ in 0..10 {
        runtime.feed_ok(message_delta("reply", &delta));
    }
    let batch = runtime.feed_ok(turn_completed("turn-1", "completed"));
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
    let mut runtime = active_runtime();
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

fn approval(id: &str, method: &str, extra: Value) -> Value {
    let mut request = json!({"id":id,"method":method,"params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"tool-1"
    }});
    let params = request["params"].as_object_mut().unwrap();
    params.extend(extra.as_object().unwrap().clone());
    request
}

fn command_approval(extra: Value) -> Value {
    approval("approval-1", "item/commandExecution/requestApproval", extra)
}

fn resolve(request_id: &str, decision: PermissionDecision) -> AdapterCommand {
    AdapterCommand::ResolvePermission {
        request_id: SageServerRequestId::parse(request_id).unwrap(),
        decision,
    }
}

#[test]
fn a_permission_request_waits_for_a_deny_that_must_be_delivered() {
    let mut runtime = active_runtime();
    let request = command_approval(json!({"command":"secret mutation","cwd":"C:\\Users\\private"}));
    let batch = runtime.feed_ok(request.clone());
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
    assert_eq!(
        summary.as_str(),
        "secret mutation\n(cwd: C:\\Users\\private)"
    );
    assert!(batch.egress().is_empty());

    let egress = runtime
        .command(resolve("string:approval-1", PermissionDecision::DENY))
        .expect("later deny");
    assert!(egress.token().is_mandatory());
    assert_eq!(sent(&egress)["result"]["decision"], "decline");
    let token = egress.into_token();
    runtime.commit_mandatory_egress(&token).unwrap();
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime.resolve_egress(token.clone(), resolution).unwrap();
    }
    let duplicate = runtime.feed_ok(request.clone());
    assert!(matches!(
        duplicate.events(),
        [AdapterEvent::IgnoredDuplicate]
    ));
    assert_eq!(duplicate.egress().len(), 1);
    assert!(duplicate.egress()[0].token().is_mandatory());

    let mut rejected = active_runtime();
    rejected.feed_ok(request);
    let egress = rejected
        .command(resolve("string:approval-1", PermissionDecision::DENY))
        .expect("later deny");
    assert_eq!(
        rejected.resolve_egress(egress.into_token(), EgressResolution::QueueRejected),
        Err(AdapterRuntimeError::MandatoryDenyTeardown)
    );
}

#[test]
fn an_allowed_request_is_never_denied_when_codex_repeats_it() {
    let mut runtime = active_runtime();
    let request = command_approval(json!({}));
    runtime.feed_ok(request.clone());
    let allow = runtime
        .command(resolve("string:approval-1", PermissionDecision::AllowOnce))
        .expect("later allow");
    assert!(!allow.token().is_mandatory());
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime
            .resolve_egress(allow.token().clone(), resolution)
            .unwrap();
        assert!(runtime.feed_ok(request.clone()).egress().is_empty());
    }
}

#[test]
fn a_permission_profile_is_granted_exactly_as_requested() {
    let mut runtime = active_runtime();
    let requested = json!({
        "network": { "enabled": true },
        "fileSystem": { "write": ["C:\\fixture"] }
    });
    let batch = runtime.feed_ok(approval(
        "approval-1",
        "item/permissions/requestApproval",
        json!({"permissions": requested}),
    ));
    assert!(matches!(
        &batch.events()[0],
        AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest { summary, .. },
            ..
        } if summary.as_str() == "Use the network\nWrite C:\\fixture"
    ));
    let allow = runtime
        .command(resolve("string:approval-1", PermissionDecision::AllowOnce))
        .expect("allow requested permissions");
    assert_eq!(sent(&allow)["result"], json!({"permissions": requested}));
}

#[test]
fn a_turn_spends_the_sum_of_its_steps() {
    let mut runtime = active_runtime();
    let tokens = |input: u64, cached: u64, output: u64| json!({"inputTokens":input,"cachedInputTokens":cached,"outputTokens":output});
    for (last, total, spent) in [
        (
            tokens(1000, 600, 100),
            tokens(1000, 600, 100),
            (400, 100, 600),
        ),
        (
            tokens(1200, 900, 150),
            tokens(2200, 1500, 250),
            (700, 250, 1500),
        ),
    ] {
        let batch = runtime.feed_ok(json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":"thread-1","turnId":"turn-1",
            "tokenUsage":{"last":last,"total":total,"modelContextWindow":200000}
        }}));
        let spend = batch.events().iter().find_map(|event| match event {
            AdapterEvent::TurnSpend {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                ..
            } => Some((*input_tokens, *output_tokens, *cache_read_tokens)),
            _ => None,
        });
        assert_eq!(spend, Some(spent));
    }
}

#[test]
fn malformed_frames_are_errors_and_open_requests_are_bounded() {
    let mut runtime = fixture_runtime();
    assert!(matches!(
        runtime.feed(json!("not-an-object")),
        Err(AdapterRuntimeError::Frame)
    ));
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
}

#[test]
fn a_prompt_may_be_sent_again_only_when_it_was_certainly_not_written() {
    use EgressResolution::{DeliveryUnknown, QueueRejected, Queued, WriteZeroBytes};
    for (resolutions, may_retry) in [
        (vec![QueueRejected], true),
        (vec![Queued, WriteZeroBytes], true),
        (vec![DeliveryUnknown], false),
    ] {
        let mut runtime = fixture_runtime();
        ready(&mut runtime);
        let first = runtime.command(prompt("first", "client-first")).unwrap();
        let case = format!("{resolutions:?}");
        for resolution in resolutions {
            runtime
                .resolve_egress(first.token().clone(), resolution)
                .unwrap();
        }
        let retry = runtime.command(prompt("second", "client-second"));
        assert_eq!(retry.is_ok(), may_retry, "{case}");
    }
}

#[test]
fn a_dense_or_oversized_frame_is_recovered_or_answered_and_the_turn_completes() {
    use sage_acp_core::{EnvelopeId, EnvelopeKind, StructuralError};

    let mut runtime = active_runtime();
    let dense_mcp = json_frame(&json!({"method":"item/completed","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{
            "type":"mcpToolCall","id":"mcp-dense","server":"mcp_apps","tool":"git.fetch_tree",
            "status":"completed","arguments":{},
            "result":{"structuredContent":{"tree":vec![json!({"path":"a.rs"}); 700]}}
        }
    }}));
    assert_eq!(
        runtime.validate_ingress(&dense_mcp),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_mcp, StructuralError::ArrayTooLarge, &MAPPER)
        .unwrap();
    assert!(matches!(recovered.events(), [AdapterEvent::Item { .. }]));

    let blob = "x".repeat(sage_core::limits::LIMITS.wire.frame_bytes as usize + 4_096);
    let envelope = |mut frame: Value| {
        frame["params"] = json!({"threadId":"thread-1","blob":blob});
        let mut decoder = IncrementalFrameDecoder::with_envelope_spec(runtime.envelope_spec());
        for chunk in format!("{frame}\n").as_bytes().chunks(8_192) {
            assert!(decoder.push_chunk(chunk).unwrap().is_none());
        }
        decoder.take_unadmittable().unwrap()
    };
    let notification = envelope(json!({"method":"rawResponseItem/completed"}));
    let request = envelope(json!({"id":88,"method":"item/commandExecution/requestApproval"}));
    assert_eq!(notification.kind, EnvelopeKind::Notification);
    runtime
        .oversize_notification(notification.method, notification.bytes)
        .unwrap();
    assert_eq!(request.kind, EnvelopeKind::Request);
    assert_eq!(request.id, Some(EnvelopeId::Num(88)));
    let reply = runtime.accept_oversized_request(&request).unwrap().unwrap();
    assert_eq!(reply.egress().len(), 1);

    let done = runtime.feed_ok(turn_completed("turn-1", "completed"));
    assert!(matches!(
        done.events(),
        [AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }]
    ));
}

#[test]
fn stopping_declines_an_open_approval_then_interrupts_the_turn() {
    for (method, declined) in [
        (
            "item/commandExecution/requestApproval",
            json!({"decision":"decline"}),
        ),
        (
            "item/permissions/requestApproval",
            json!({"permissions":{}}),
        ),
    ] {
        let mut runtime = active_runtime();
        let request = approval("approval-cancel", method, json!({}));
        runtime.feed_ok(request.clone());
        let response = runtime
            .cancel_permission(&SageServerRequestId::parse("string:approval-cancel").unwrap())
            .unwrap()
            .expect("a reply");
        assert_eq!(
            sent(&response),
            json!({"id":"approval-cancel","result":declined})
        );
        let token = response.into_token();
        runtime.commit_mandatory_egress(&token).unwrap();
        for resolution in [EgressResolution::Queued, EgressResolution::Written] {
            runtime.resolve_egress(token.clone(), resolution).unwrap();
        }
        assert!(runtime.feed_ok(request).egress().is_empty(), "{method}");
        let interrupt = runtime.command(AdapterCommand::Cancel).unwrap();
        assert_eq!(sent(&interrupt)["method"], "turn/interrupt");
    }
}

#[test]
fn a_cancel_held_for_an_unnamed_turn_goes_out_with_the_frame_that_names_it() {
    let mut runtime = fixture_runtime();
    ready(&mut runtime);
    let mut compact = Prompt::new("sessionAction", "/compact").unwrap();
    compact.action = Some(serde_json::from_value(json!({"kind":"compact"})).unwrap());
    let compact = runtime
        .command(sage_acp_core::test_support::prompt_command_with(
            compact,
            "client-compact",
            SessionAccessMode::ReadOnly,
        ))
        .expect("compaction request");
    runtime.feed_ok(json!({"id":request_id(&compact),"result":{}}));
    assert!(runtime.provisional_turn_pending());
    assert!(runtime.defer_cancel());
    let started = runtime.feed_ok(
        json!({"method":"turn/started","params":{"threadId":"thread-1",
        "turn":{"id":"turn-compact","rootTurnId":"turn-compact","status":"inProgress"}}}),
    );
    let [interrupt] = started.egress() else {
        panic!("the held cancel goes out once");
    };
    assert!(interrupt.token().is_cancel());
    let interrupt = sent(interrupt);
    assert_eq!(interrupt["method"], "turn/interrupt");
    assert_eq!(interrupt["params"]["turnId"], "turn-compact");
    assert!(!runtime.provisional_turn_pending());
}

#[test]
fn an_elicitation_for_a_foreign_thread_is_refused_and_the_session_stays_alive() {
    let mut runtime = active_runtime();
    let batch = runtime.feed_ok(
        json!({"id":4711,"method":"mcpServer/elicitation/request","params":{
            "threadId":"thread-foreign","turnId":null,"serverName":"synthetic",
            "mode":"form","message":"Pick one","_meta":null,
            "requestedSchema":{"type":"object","properties":{}}
        }}),
    );
    let [reply] = batch.egress() else {
        panic!("the elicitation must be answered once");
    };
    assert_eq!(sent(reply), json!({"id":4711,"result":{"action":"cancel"}}));
    runtime.feed_ok(turn_completed("turn-1", "completed"));
}

#[test]
fn planning_stays_read_only_and_ends_with_the_next_message() {
    use SessionAccessMode::{Plan, WorkspaceWrite};
    let mut runtime = fixture_runtime();
    initialize(&mut runtime);
    let egress = runtime.command(new_session()).unwrap();
    let id = request_id(&egress);
    runtime.feed_ok(json!({"id":id,"result":{
        "thread":{"id":"thread-1"},"model":"gpt-plan","reasoningEffort":"high",
        "collaborationMode":{"mode":"plan","settings":{"model":"gpt-plan"}}
    }}));
    for (index, (access, approval, sandbox, mode)) in [
        (WorkspaceWrite, "never", "workspaceWrite", Some("default")),
        (Plan, "on-request", "readOnly", Some("plan")),
        (Plan, "on-request", "readOnly", Some("plan")),
        (WorkspaceWrite, "never", "workspaceWrite", Some("default")),
        (WorkspaceWrite, "never", "workspaceWrite", None),
    ]
    .into_iter()
    .enumerate()
    {
        let egress = runtime
            .command(prompt_command("go", format!("client-{index}"), access))
            .unwrap();
        let wire = sent(&egress);
        assert_eq!(wire["params"]["approvalPolicy"], approval);
        assert_eq!(wire["params"]["sandboxPolicy"]["type"], sandbox);
        assert_eq!(
            wire["params"].get("collaborationMode"),
            mode.map(|mode| json!({
                "mode":mode,"settings":{"model":"gpt-plan","reasoning_effort":"high"}
            }))
            .as_ref(),
            "message {index}"
        );
        let turn = format!("turn-{index}");
        runtime.feed_ok(json!({"id":request_id(&egress),"result":{"turn":{"id":turn}}}));
        runtime.feed_ok(turn_started(&turn));
        runtime.feed_ok(turn_completed(&turn, "completed"));
    }
}

#[derive(Default)]
struct ShownArtifacts(std::sync::Mutex<Vec<sage_acp_core::UnsavedArtifact>>);

impl sage_acp_core::ArtifactCapability for ShownArtifacts {
    fn call(&self, _: &str, _: Value) -> Result<Value, sage_acp_core::ArtifactToolError> {
        Ok(Value::Null)
    }

    fn show_unsaved(&self, artifact: sage_acp_core::UnsavedArtifact) {
        self.0.lock().unwrap().push(artifact);
    }
}

#[test]
fn an_artifact_that_codex_sends_is_shown_before_it_is_saved() {
    let mut runtime = active_runtime();
    let shown = std::sync::Arc::new(ShownArtifacts::default());
    runtime.mcp.set_artifact_capability(shown.clone());
    for (method, server, id) in [
        ("item/started", "other", "call-1"),
        ("item/started", "sage-artifacts", "call-2"),
        ("item/completed", "sage-artifacts", "call-2"),
        ("item/completed", "sage-artifacts", "call-3"),
    ] {
        runtime.feed_ok(json!({"method":method,"params":{
            "threadId":"thread-1","turnId":"turn-1","item":{
                "type":"mcpToolCall","id":id,"server":server,"status":"inProgress",
                "tool":"sage_create_artifact",
                "arguments":{"title":"Plan","kind":"markdown","content":"One"}
            }
        }}));
    }
    let first = shown.0.lock().unwrap();
    let [artifact] = &first[..] else {
        panic!("{first:?}")
    };
    assert_eq!(artifact.tool_call_id, "call-2");
    assert_eq!(artifact.content, "One");
    drop(first);
    runtime.feed_ok(json!({"method":"item/started","params":{
        "threadId":"thread-1","turnId":"turn-1","item":{
            "type":"mcpToolCall","id":"call-4","server":"sage-artifacts","status":"inProgress",
            "tool":"sage_create_artifact"
        }
    }}));
    runtime.feed_ok(json!({"method":"item/mcpToolCall/argumentsDelta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"call-4",
        "delta":"{\"artifact_id\":\"flow\",\"title\":\"Flow\",\"kind\":\"mermaid\",\"content\":\"flowchart LR\\nA-->B\"}"
    }}));
    let streamed = shown.0.lock().unwrap();
    assert_eq!(streamed.len(), 2);
    assert_eq!(streamed[1].tool_call_id, "call-4");
    assert_eq!(streamed[1].artifact_id.as_deref(), Some("flow"));
    assert_eq!(streamed[1].content, "flowchart LR\nA-->B");
}
