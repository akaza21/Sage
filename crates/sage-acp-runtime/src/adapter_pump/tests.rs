use sage_acp_core::validate_structure;
use sage_binding_codex::test_identity::{MANAGED_CODEX_HOME, user_agent};
use std::{collections::VecDeque, future::Future, sync::Mutex};

use crate::{ProjectionPublishError, ProjectionPublishStatus, TurnNotice};
use sage_acp_core::Prompt;
use sage_acp_core::{
    ActivityRole, AdapterBatch, AdapterCommand, AdapterEvent, AdapterIdentity, AdapterRuntimeError,
    EgressResolution, EgressToken, Frame, FrameWriteOutcome, OutboundFrame,
};
use sage_acp_protocol::{
    contract::{
        EntityRevision, ProjectionRevision, RequiredText, SafeText, SageTurnId, SchemaVersionV1,
    },
    intent::{
        ActivityProvenanceV1, ActivitySourceKind, CapabilitySnapshotV1, SafeResourceLocation,
        SafeResourceRef, ToolCategory, UnavailableResourceReason,
    },
    lifecycle::{ActivityLifecycle, DeliveryState, ItemLifecycle, ServerRequestState, ToolState},
    permissions::PermissionIntent,
};

use super::coalescer::{NormalizedFact, PendingIngress};
use super::*;
use sage_acp_core::RefusalDetail;
use sage_binding_codex::{CodexRuntime, Platform};

#[test]
fn goal_active_response_first_mismatch_never_commits_the_provisional_turn() {
    runtime().block_on(async {
        let (mut pump, shared, prompt_id) = goal_active_codex_pump();
        assert!(pump.push_stdout_chunk(&codex_line(serde_json::json!({
            "id":prompt_id,"result":{"turn":{"id":"turn-A"}}
        })), 1).await.unwrap());
        assert!(shared.0.lock().unwrap().durable_batches.is_empty(),
            "response Turn A is provisional, not durable");
        assert!(pump.push_stdout_chunk(&codex_line(serde_json::json!({
            "method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-B"}}
        })), 2).await.unwrap());
        assert!(shared.0.lock().unwrap().durable_batches.is_empty(),
            "Running B waits for the matching userMessage.clientId");
        assert!(pump.push_stdout_chunk(&codex_line(serde_json::json!({
            "method":"item/started","params":{"threadId":"thread-1","turnId":"turn-B",
                "item":{"id":"echo-1","type":"userMessage","clientId":"client-1","text":"Inspect only"}}
        })), 3).await.unwrap());
        assert!(pump.push_stdout_chunk(&codex_line(serde_json::json!({
            "method":"item/started","params":{"threadId":"thread-1","turnId":"turn-B",
                "item":{"id":"reply-1","type":"agentMessage","text":"Ready"}}
        })), 4).await.unwrap());
        assert!(pump.push_stdout_chunk(&codex_line(serde_json::json!({
            "method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-B","status":"completed"}}
        })), 5).await.unwrap());
        let states = shared.0.lock().unwrap().durable_batches.iter().flatten().filter_map(|event| {
            match event { DurableAdapterEvent::Turn { state, .. } => Some(*state), _ => None }
        }).collect::<Vec<_>>();
        assert_eq!(states, [TurnState::Running, TurnState::Completed]);
        let notices = shared.0.lock().unwrap().turn_notices.clone();
        assert_eq!(
            notices.last(),
            Some(&TurnNotice::Possible),
            "only the completion may admit a notice"
        );
        assert!(notices[..notices.len() - 1].iter().all(|notice| *notice == TurnNotice::None));
        assert!(shared.0.lock().unwrap().durable_batches.iter().flatten().any(|event| matches!(
            event,
            DurableAdapterEvent::Item { external_item_id, .. } if external_item_id.as_str() == "reply-1"
        )));
        assert_eq!(pump.intent.active_turn.external_turn_id.as_ref().unwrap().as_str(), "turn-B");
    });
}

fn ready_codex() -> CodexRuntime {
    let mut codex = CodexRuntime::fixture(Platform::WindowsX86_64);
    let init = codex.command(AdapterCommand::Initialize).unwrap();
    codex
        .resolve_egress(init.into_token(), EgressResolution::Queued)
        .unwrap();
    let initialized = codex
        .ingest(
            &codex_frame(serde_json::json!({"id":1,"result":{
                "userAgent":user_agent("sage", "unknown"),
                "codexHome":MANAGED_CODEX_HOME,
                "platformFamily":"windows","platformOs":"windows"
            }})),
            &Mapper,
        )
        .unwrap();
    codex
        .resolve_egress(
            initialized.egress()[0].token().clone(),
            EgressResolution::Queued,
        )
        .unwrap();
    let start = codex
        .command(AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: None,
        })
        .unwrap();
    codex
        .ingest(
            &codex_frame(serde_json::json!({
                "id": codex_request_id(&start),"result":{"thread":{"id":"thread-1"}}
            })),
            &Mapper,
        )
        .unwrap();
    codex
}

fn goal_active_codex_pump() -> (AdapterPump<CodexRuntime, FakeJournal, Mapper>, Shared, u64) {
    let mut codex = ready_codex();
    codex.enable_observed_goal_for_test();
    let prompt = codex
        .command(sage_acp_core::test_support::prompt_command(
            "Inspect only",
            "client-1",
            sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        ))
        .unwrap();
    let prompt_id = codex_request_id(&prompt);
    let (pump, shared) = codex_pump(codex);
    (pump, shared, prompt_id)
}

struct CaptureTransport(Vec<u8>);

fn child_turns_read(child: &str, parent: &str) -> sage_acp_core::NativeRead {
    sage_acp_core::NativeRead::ChildTurns {
        child_thread_id: child.into(),
        parent_thread_id: parent.into(),
        cursor: None,
    }
}

async fn push_chunked_8k(
    pump: &mut AdapterPump<CodexRuntime, FakeJournal, Mapper>,
    bytes: &[u8],
    at: i64,
) {
    for chunk in bytes.chunks(8 * 1024) {
        pump.push_stdout_chunk(chunk, at).await.unwrap();
        while pump.has_pending_stdout_input() {
            pump.drain_stdout(at).await.unwrap();
        }
    }
}

fn start_child_turns_read(
    pump: &mut AdapterPump<CodexRuntime, FakeJournal, Mapper>,
) -> serde_json::Value {
    write_child_request(pump, &child_turns_read("child-1", "thread-1"))
}

#[test]
fn correlated_in_frame_child_capacity_settles_without_poisoning_the_parent() {
    runtime().block_on(async {
        let (mut pump, shared, _) = goal_active_codex_pump();
        pump.adapter.learn_child_for_test("child-1");
        let request = start_child_turns_read(&mut pump);
        let items = (0..1025)
            .map(|index| serde_json::json!({"id":format!("item-{index}"),"type":"agentMessage","text":"text"}))
            .collect::<Vec<_>>();
        let turns = items.chunks(512).enumerate().map(|(index, items)| {
            serde_json::json!({"id":format!("child-turn-{index}"),"status":"completed",
                "itemsView":"full","items":items})
        }).collect::<Vec<_>>();
        let reply = codex_line(
            serde_json::json!({"id":request["id"],"result":{"data":turns,"nextCursor":null}}),
        );
        assert!(reply.len() < 1_048_576);
        let mut decoder = IncrementalFrameDecoder::new();
        for chunk in reply.chunks(8 * 1024) {
            if let Some(frame) = decoder.push_chunk(chunk).unwrap() {
                assert!(
                    validate_structure(&frame).is_ok(),
                    "capacity fixture must reach the child transcript total-item limit"
                );
            }
        }
        push_chunked_8k(&mut pump, &reply, 11).await;
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::TooLarge)
        ));
        assert!(!pump.adapter.child_read_pending());
        start_child_turns_read(&mut pump);
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn correlated_child_rejection_is_bounded_and_does_not_poison_the_parent() {
    runtime().block_on(async {
        let (mut pump, shared, _) = goal_active_codex_pump();
        pump.adapter.learn_child_for_test("child-1");
        let request = start_child_turns_read(&mut pump);
        let reply = codex_line(serde_json::json!({"id":request["id"],"error":{
            "code":-32000,"message":"private rejection details"
        }}));
        assert!(pump.push_stdout_chunk(&reply, 11).await.unwrap());
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::Rejected)
        ));
        assert!(!pump.adapter.child_read_pending());
        let next = start_child_turns_read(&mut pump);
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":next["id"],"result":{"data":[],"nextCursor":null}}),
                12
            )
            .await
            .unwrap()
        );
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::TurnsPage(_))
        ));
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn late_and_duplicate_same_id_replies_after_rejection_do_not_settle_the_next_child_read() {
    runtime().block_on(async {
        let (mut pump, shared, prompt_id) = goal_active_codex_pump();
        pump.adapter.learn_child_for_test("child-1");
        let rejected_id = start_child_turns_read(&mut pump)["id"].as_u64().unwrap();
        let rejection = codex_line(serde_json::json!({"id":rejected_id,"error":{
            "code":-32000,"message":"private rejection details"
        }}));
        assert!(pump.push_stdout_chunk(&rejection, 11).await.unwrap());
        assert_eq!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::Rejected)
        );
        assert!(!pump.adapter.child_read_pending());
        let late_success = codex_line(
            serde_json::json!({"id":rejected_id,"result":{"data":[],"nextCursor":null}}),
        );
        for reply in [&rejection, &late_success] {
            assert!(pump.push_stdout_chunk(reply, 12).await.unwrap());
            assert!(pump.take_native_rpc_reply().is_none());
        }
        let next_id = start_child_turns_read(&mut pump)["id"].as_u64().unwrap();
        assert_ne!(next_id, rejected_id);
        for reply in [&rejection, &late_success] {
            assert!(pump.push_stdout_chunk(reply, 13).await.unwrap());
            assert!(pump.take_native_rpc_reply().is_none());
            assert!(pump.adapter.child_read_pending());
        }
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":next_id,"result":{"data":[],"nextCursor":null}}),
                14
            )
            .await
            .unwrap()
        );
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::TurnsPage(_))
        ));
        assert!(!pump.adapter.child_read_pending());
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":prompt_id,"result":{"turn":{"id":"turn-A"}}}),
                15
            )
            .await
            .unwrap()
        );
        assert!(pump.take_native_rpc_reply().is_none());
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

impl EgressTransport for CaptureTransport {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        self.0 = frame.payload().to_vec();
        FrameWriteOutcome::Complete
    }
}

#[test]
fn foreign_oversize_keeps_child_read_pending_until_actual_reply() {
    runtime().block_on(async {
        let (mut pump, shared, prompt_id) = goal_active_codex_pump();
        pump.adapter.learn_child_for_test("child-1");
        let request = start_child_turns_read(&mut pump);
        let child_id = request["id"].as_u64().unwrap();
        assert_eq!(request["method"], "thread/turns/list");
        assert_eq!(request["params"]["itemsView"], "full");
        assert_eq!(request["params"]["sortDirection"], "asc");
        let foreign = format!("{{\"id\":999,\"result\":\"{}\"}}\n", "x".repeat(1_048_576));
        push_chunked_8k(&mut pump, foreign.as_bytes(), 10).await;
        assert!(pump.adapter.child_read_pending());
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":child_id,"result":{"data":[],"nextCursor":null}}),
                11
            )
            .await
            .unwrap()
        );
        assert!(matches!(pump.take_native_rpc_reply(), Some(sage_acp_core::NativeRpcReply::TurnsPage(page))
            if page.turns.is_empty() && page.next_cursor.is_none()));
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":prompt_id,"result":{"turn":{"id":"turn-A"}}}),
                12
            )
            .await
            .unwrap()
        );
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn correlated_oversize_settles_too_large_and_tombstones_late_reply() {
    runtime().block_on(async {
        let (mut pump, shared, prompt_id) = goal_active_codex_pump();
        pump.adapter.learn_child_for_test("child-1");
        let id = start_child_turns_read(&mut pump)["id"].as_u64().unwrap();
        let oversize = format!("{{\"id\":{id},\"result\":\"{}\"}}\n", "x".repeat(1_048_576));
        push_chunked_8k(&mut pump, oversize.as_bytes(), 10).await;
        assert!(!pump.adapter.child_read_pending());
        assert_eq!(
            pump.take_native_rpc_reply(),
            Some(sage_acp_core::NativeRpcReply::TooLarge)
        );
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":id,"result":{"data":[],"nextCursor":null}}),
                11
            )
            .await
            .unwrap()
        );
        assert!(pump.take_native_rpc_reply().is_none());
        assert!(
            push_codex(
                &mut pump,
                serde_json::json!({"id":prompt_id,"result":{"turn":{"id":"turn-A"}}}),
                12
            )
            .await
            .unwrap()
        );
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

async fn push_codex(
    pump: &mut AdapterPump<CodexRuntime, FakeJournal, Mapper>,
    value: serde_json::Value,
    now: i64,
) -> Result<bool, AdapterPumpError> {
    pump.push_stdout_chunk(&codex_line(value), now).await
}

async fn provisional_goal_active_codex(
    start_turn_b: bool,
) -> (AdapterPump<CodexRuntime, FakeJournal, Mapper>, Shared, u64) {
    let (mut pump, shared, prompt_id) = goal_active_codex_pump();
    push_codex(
        &mut pump,
        serde_json::json!({"id":prompt_id,"result":{"turn":{"id":"turn-A"}}}),
        1,
    )
    .await
    .unwrap();
    if start_turn_b {
        push_codex(
            &mut pump,
            serde_json::json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-B"}}}),
            2,
        )
        .await
        .unwrap();
    }
    (pump, shared, prompt_id)
}

#[test]
fn goal_active_mismatch_rejects_unverified_first_item_without_durable_identity() {
    runtime().block_on(async {
        for item in [
            serde_json::json!({"id":"echo-1","type":"userMessage","clientId":"other-client"}),
            serde_json::json!({"id":"echo-1","type":"userMessage"}),
            serde_json::json!({"id":"item-1","type":"reasoning","summary":["unverified"]}),
        ] {
            let (mut pump, shared, _) = provisional_goal_active_codex(true).await;
            assert!(
                push_codex(
                    &mut pump,
                    serde_json::json!({"method":"item/started","params":{"threadId":"thread-1","turnId":"turn-B","item":item}}),
                    3,
                )
                .await
                .is_err()
            );
            assert!(pump.teardown_required());
            assert!(shared.0.lock().unwrap().durable_batches.is_empty());
        }
    });
}

#[test]
fn goal_active_mismatch_rejects_a_second_started_turn_before_verification() {
    runtime().block_on(async {
        let (mut pump, shared, _) = provisional_goal_active_codex(true).await;
        assert!(matches!(
            push_codex(
                &mut pump,
                serde_json::json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-C"}}}),
                3,
            )
            .await,
            Err(AdapterPumpError::Adapter(AdapterRuntimeError::Operation))
        ));
        assert!(pump.teardown_required());
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn goal_active_provisional_turn_expires_without_another_wire_frame() {
    runtime().block_on(async {
        let (mut pump, shared, _) = provisional_goal_active_codex(false).await;
        assert_eq!(pump.next_deferred_flush_deadline_millis(), Some(10_001));
        assert!(!pump.flush_deferred_if_needed(10_000).await.unwrap());
        assert!(matches!(
            pump.flush_deferred_if_needed(10_001).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn goal_active_provisional_turn_refuses_steer_until_client_verification() {
    runtime().block_on(async {
        let (mut pump, shared, _) = provisional_goal_active_codex(false).await;
        assert!(matches!(
            pump.queue_steer(
                Prompt::new("prompt", "Change direction").unwrap(),
                RequiredText::new("client", "steer-1").unwrap(),
            ),
            Err(AdapterPumpError::Intent)
        ));
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
        push_codex(
            &mut pump,
            serde_json::json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-B"}}}),
            2,
        )
        .await
        .unwrap();
        push_codex(
            &mut pump,
            serde_json::json!({"method":"item/started","params":{"threadId":"thread-1","turnId":"turn-B",
                "item":{"id":"echo-1","type":"userMessage","clientId":"client-1"}}}),
            3,
        )
        .await
        .unwrap();
        assert!(
            pump.queue_steer(
                Prompt::new("prompt", "Change direction").unwrap(),
                RequiredText::new("client", "steer-2").unwrap(),
            )
            .is_ok()
        );
    });
}

fn codex_line(value: serde_json::Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    bytes
}

fn codex_frame(value: serde_json::Value) -> Frame {
    let mut decoder = IncrementalFrameDecoder::new();
    decoder.push_chunk(&codex_line(value)).unwrap().unwrap()
}

fn codex_request_id(egress: &AdapterEgress) -> u64 {
    serde_json::from_slice::<serde_json::Value>(egress.frame().payload()).unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn codex_pump(codex: CodexRuntime) -> (AdapterPump<CodexRuntime, FakeJournal, Mapper>, Shared) {
    let shared = Shared(Arc::new(Mutex::new(FakeState::default())));
    let publisher: Arc<dyn ProjectionPublisher> = Arc::new(FakePublisher {
        shared: shared.clone(),
        outcomes: Mutex::new(VecDeque::new()),
    });
    let mut scope = session_intent();
    scope.binding_digest = [9; 32];
    scope.session_id = SageAgentSessionId::parse("session-codex-runtime").unwrap();
    scope.external_session_id = ExternalId::new("session", "thread-1").unwrap();
    let pump = AdapterPump::new(
        codex,
        FakeJournal {
            shared: shared.clone(),
            outcomes: VecDeque::new(),
            allow_rebind: true,
            next_projection: 0,
            turn_id: turn("one"),
            turn_state: TurnState::Sending,
            turn_revision: 1,
        },
        Mapper,
        publisher,
        scope.bind_turn(ActiveTurnIntent {
            turn_id: turn("one"),
            external_turn_id: None,
            client_message_id: RequiredText::new("client", "client-1").unwrap(),
        }),
    )
    .unwrap();
    (pump, shared)
}

#[derive(Default)]
struct FakeState {
    batches: VecDeque<AdapterBatch>,
    commands: Vec<&'static str>,
    resolutions: Vec<EgressResolution>,
    durable_batches: Vec<Vec<DurableAdapterEvent>>,
    request_states: Vec<ServerRequestState>,
    resolved_request_ids: Vec<String>,
    permission_failure: Option<(ServerRequestState, PumpJournalError)>,
    log: Vec<&'static str>,
    turn_notices: Vec<TurnNotice>,
    ingest_error: Option<AdapterRuntimeError>,
    refusal_detail: Option<RefusalDetail>,
    turn_unnamed: bool,
    config_pending: bool,
    file_preview: bool,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<FakeState>>);

type FakeAdapter = sage_acp_core::test_support::ScriptedAdapter;

fn fake_adapter(shared: Shared) -> FakeAdapter {
    let cap_shared = shared.clone();
    let refusal_shared = shared.clone();
    let defer_shared = shared.clone();
    let config_shared = shared.clone();
    let cmd_shared = shared.clone();
    let cancel_perm_shared = shared.clone();
    let ingest_shared = shared.clone();
    let adopt_shared = shared.clone();
    let decline_shared = shared.clone();
    let mandatory_shared = shared.clone();
    let resolve_shared = shared;
    FakeAdapter::new()
        .with_capabilities_fn(move || {
            cap_shared.0.lock().unwrap().file_preview.then(|| {
                let mut capabilities: CapabilitySnapshotV1 =
                    serde_json::from_str(r#"{"schemaVersion":1,"protocolVersion":"pending","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":false,"cancel":false,"rewind":{"effects":{"conversation":false,"files":false},"targets":"latestTurn","forkAt":false,"onResume":false},"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#).unwrap();
                capabilities.rewind.effects.file_preview = true;
                capabilities
            })
        })
        .with_refusal_detail_fn(move || refusal_shared.0.lock().unwrap().refusal_detail.clone())
        .with_defer_cancel(move || defer_shared.0.lock().unwrap().turn_unnamed)
        .with_config_pending(move || config_shared.0.lock().unwrap().config_pending)
        .on_command(move |next_request, command| {
            if let AdapterCommand::ResolvePermission {
                request_id: resolved_request_id,
                decision,
            } = command
            {
                cmd_shared
                    .0
                    .lock()
                    .unwrap()
                    .resolved_request_ids
                    .push(resolved_request_id.as_str().to_owned());
                let request_id = ExternalId::new("request", "external-request")
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                let token = match decision {
                    sage_acp_protocol::permissions::PermissionDecision::Ask => {
                        EgressToken::protocol_notification()
                    }
                    sage_acp_protocol::permissions::PermissionDecision::AllowOnce
                    | sage_acp_protocol::permissions::PermissionDecision::AllowAlways(_)
                    | sage_acp_protocol::permissions::PermissionDecision::Answer(_) => {
                        EgressToken::permission_allow(request_id)
                    }
                    sage_acp_protocol::permissions::PermissionDecision::Deny(_) => {
                        EgressToken::mandatory_deny(request_id, false)
                    }
                };
                cmd_shared.0.lock().unwrap().commands.push("permission");
                return Ok(AdapterEgress::new(
                    OutboundFrame::new(br#"{\"permission\":true}"#.to_vec())
                        .map_err(|_| AdapterRuntimeError::Frame)?,
                    token,
                ));
            }
            let cancel = matches!(command, AdapterCommand::Cancel);
            let name = if cancel { "cancel" } else { "command" };
            cmd_shared.0.lock().unwrap().commands.push(name);
            *next_request += 1;
            let token = if cancel {
                EgressToken::cancel_request(*next_request)
            } else {
                EgressToken::request(*next_request)
            };
            Ok(AdapterEgress::new(
                OutboundFrame::new(format!(r#"{{"id":{next_request}}}"#).into_bytes()).unwrap(),
                token,
            ))
        })
        .on_cancel_permission(move |request_id| {
            cancel_perm_shared.0.lock().unwrap().log.push("prepareCancel");
            let external = ExternalId::new("permissionRequest", request_id.as_str())
                .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
            let frame = OutboundFrame::new(
                format!(
                    r#"{{"jsonrpc":"2.0","id":"{}","result":{{"outcome":{{"outcome":"cancelled"}}}}}}"#,
                    request_id.as_str()
                )
                .into_bytes(),
            )
            .map_err(|_| AdapterRuntimeError::Frame)?;
            Ok(AdapterEgress::new(
                frame,
                EgressToken::permission_cancel(external),
            ))
        })
        .on_ingest(move |_, _| {
            let mut state = ingest_shared.0.lock().unwrap();
            if let Some(error) = state.ingest_error.take() {
                return Err(error);
            }
            state
                .batches
                .pop_front()
                .ok_or(AdapterRuntimeError::Operation)
        })
        .on_adopt_turn(move |_, _| {
            let mut state = adopt_shared.0.lock().unwrap();
            state.log.push("adopt");
            state
                .batches
                .pop_front()
                .ok_or(AdapterRuntimeError::Operation)
        })
        .on_decline_turn(move || {
            decline_shared.0.lock().unwrap().log.push("decline");
            Ok(vec![AdapterEgress::new(
                OutboundFrame::new(br#"{"interrupt":true}"#.to_vec()).unwrap(),
                EgressToken::settling(),
            )])
        })
        .on_commit_mandatory_egress(move |_| {
            mandatory_shared.0.lock().unwrap().log.push("mandatory");
            Ok(())
        })
        .on_resolve_egress(move |_, resolution| {
            resolve_shared.0.lock().unwrap().resolutions.push(resolution);
            Ok(())
        })
}

struct FakeJournal {
    shared: Shared,
    outcomes: VecDeque<Result<ProjectionRevision, PumpJournalError>>,
    allow_rebind: bool,
    next_projection: u64,
    turn_id: SageTurnId,
    turn_state: TurnState,
    turn_revision: u64,
}

impl AdapterBatchJournal for FakeJournal {
    fn commit(
        &mut self,
        events: Vec<DurableAdapterEvent>,
        _: usize,
    ) -> impl Future<Output = Result<JournalReceipt, PumpJournalError>> + Send {
        self.next_projection += 1;
        let outcome = self
            .outcomes
            .pop_front()
            .unwrap_or_else(|| Ok(revision(self.next_projection)));
        if let Ok(projection) = outcome {
            self.next_projection = projection.get();
        }
        for event in &events {
            if let DurableAdapterEvent::Turn { state, .. } = event
                && *state != self.turn_state
            {
                self.turn_state = *state;
                self.turn_revision += 1;
            }
        }
        let turn_id = self.turn_id.clone();
        let turn_state = self.turn_state;
        let turn_revision = self.turn_revision;
        let mut state = self.shared.0.lock().unwrap();
        state.log.push("journal");
        state.durable_batches.push(events);
        drop(state);
        async move {
            outcome.map(|projection_revision| {
                JournalReceipt::committed(
                    projection_revision,
                    AdapterTurnCursor::test_only(
                        turn_id,
                        turn_state,
                        DeliveryState::Correlated,
                        EntityRevision::new(turn_revision).unwrap(),
                        projection_revision,
                    ),
                )
            })
        }
    }

    fn transition_permission(
        &mut self,
        _: &PermissionIntent,
        request_state: ServerRequestState,
        _: i64,
    ) -> impl Future<Output = Result<ProjectionRevision, PumpJournalError>> + Send {
        self.next_projection += 1;
        let revision = revision(self.next_projection);
        let label = match request_state {
            ServerRequestState::ResponseQueued => "responseQueued",
            ServerRequestState::ResolvedDeclined => "resolvedDeclined",
            ServerRequestState::Cancelled => "cancelled",
            _ => "unexpectedRequestState",
        };
        let mut state = self.shared.0.lock().unwrap();
        state.log.push(label);
        let result = if state
            .permission_failure
            .is_some_and(|(failed, _)| failed == request_state)
        {
            let error = state.permission_failure.take().unwrap().1;
            Err(error)
        } else {
            state.request_states.push(request_state);
            Ok(revision)
        };
        std::future::ready(result)
    }

    fn try_rebind(mut self, intent: PumpIntent) -> Result<Self, (Self, PumpJournalError)> {
        if self.allow_rebind {
            self.turn_id = intent.active_turn.turn_id;
            self.turn_state = TurnState::Sending;
            self.turn_revision = 1;
            Ok(self)
        } else {
            Err((
                self,
                PumpJournalError::Rejected(super::batch_journal::JournalRejectReason::Other),
            ))
        }
    }
}

struct FakePublisher {
    shared: Shared,
    outcomes: Mutex<VecDeque<Result<ProjectionPublishStatus, ProjectionPublishError>>>,
}

impl ProjectionPublisher for FakePublisher {
    fn publish_committed(
        &self,
        event: sage_acp_core::ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        self.publish_committed_with(event, TurnNotice::None)
    }

    fn publish_committed_with(
        &self,
        _: sage_acp_core::ProjectionChangedV1,
        turn_notice: TurnNotice,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        let mut state = self.shared.0.lock().unwrap();
        state.log.push("publish");
        state.turn_notices.push(turn_notice);
        drop(state);
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(ProjectionPublishStatus::Published))
    }
}

struct Mapper;

thread_local! {
    static PROBE_ROOTS: std::cell::RefCell<Option<sage_acp_core::NativeResourceMapper>> =
        const { std::cell::RefCell::new(None) };
}

impl ResourceMapper for Mapper {
    fn map_existing(
        &self,
        _: &str,
    ) -> Result<SafeResourceRef, sage_acp_protocol::intent::UnavailableResourceReason> {
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
    }

    fn content_probe(&self, resource: &SafeResourceRef) -> Option<sage_acp_core::ContentProbe> {
        PROBE_ROOTS.with(|roots| roots.borrow().as_ref()?.probe(resource))
    }
}

struct ScriptTransport(VecDeque<FrameWriteOutcome>);

impl EgressTransport for ScriptTransport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.0.pop_front().unwrap()
    }
}

#[derive(Default)]
struct CountingTransport(usize);

impl EgressTransport for CountingTransport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.0 += 1;
        FrameWriteOutcome::Complete
    }
}

#[test]
fn normalized_events_commit_once_before_one_projection_publish() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![owned(
            vec![item("item-one"), item("item-two")],
            Vec::new(),
        )]);
        assert!(pump.push_stdout_chunk(b"{}\n", 11).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.log, ["journal", "publish"]);
        assert_eq!(state.durable_batches.len(), 1);
        assert_eq!(state.durable_batches[0].len(), 2);
        assert!(state.durable_batches[0].iter().all(|event| {
            matches!(event, DurableAdapterEvent::Item { scope, now_millis: 11, .. }
                if scope.binding_digest == "07".repeat(32))
        }));
    });
}

#[test]
fn activity_child_normalizes_atomically_and_foreign_parent_identity_is_ignored() {
    runtime().block_on(async {
        let mut foreign_parent = identity("foreign-parent");
        foreign_parent.binding_digest = [8; 32];
        let (mut pump, shared) = build_pump(vec![owned(
            vec![
                activity_item(identity("parent")),
                activity_item(foreign_parent),
            ],
            Vec::new(),
        )]);

        assert!(pump.push_stdout_chunk(b"{}\n", 11).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert!(matches!(
            state.durable_batches.as_slice(),
            [batch] if matches!(
                batch.as_slice(),
                [DurableAdapterEvent::ActivityItem(activity)] if matches!(
                    activity.as_ref(),
                    DurableActivityItem {
                        external_activity_id,
                        external_item_id,
                        parent_external_item_id,
                        role: ActivityRole::Child,
                        depth: 1,
                        observed_sequence: 1,
                        payload: NormalizedPayload::Text { text },
                        ..
                    } if external_activity_id.as_str() == "child-activity"
                    && external_item_id.as_str() == "child-item"
                    && parent_external_item_id.as_str() == "parent"
                    && text.as_str() == "child text"
                )
            )
        ));
    });
}

#[test]
fn bounded_reader_ignores_foreign_late_and_duplicate_terminal_events() {
    runtime().block_on(async {
        let mut foreign = identity("foreign-item");
        foreign.binding_digest = [8; 32];
        let (mut pump, shared) = build_pump(vec![
            owned(
                vec![AdapterEvent::Item {
                    id: foreign,
                    lifecycle: ItemLifecycle::Streaming,
                    tool_state: None,
                    payload: text("foreign"),
                }],
                Vec::new(),
            ),
            owned(vec![terminal(TurnState::Completed)], Vec::new()),
            owned(
                vec![terminal(TurnState::Completed), item("late-item")],
                Vec::new(),
            ),
        ]);
        assert!(pump.push_stdout_chunk(b"{}\r\n{}\n{}\n", 12).await.unwrap());
        assert!(pump.drain_stdout(13).await.unwrap());
        assert!(pump.drain_stdout(14).await.unwrap());
        assert!(!pump.drain_stdout(15).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.durable_batches.len(), 1);
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [DurableAdapterEvent::Turn {
                state: TurnState::Completed,
                ..
            }]
        ));
    });
}

#[test]
fn first_correlated_adapter_event_binds_external_turn_identity_once() {
    runtime().block_on(async {
        let first = identity("first-item");
        let mut alias = identity("alias-item");
        alias.turn_id = Some(ExternalId::new("turn", "foreign-turn").unwrap());
        let (mut pump, shared) = build_pump(vec![
            owned(
                vec![AdapterEvent::Item {
                    id: first,
                    lifecycle: ItemLifecycle::Streaming,
                    tool_state: None,
                    payload: text("first"),
                }],
                Vec::new(),
            ),
            owned(
                vec![AdapterEvent::Item {
                    id: alias,
                    lifecycle: ItemLifecycle::Streaming,
                    tool_state: None,
                    payload: text("foreign"),
                }],
                Vec::new(),
            ),
        ]);
        pump.intent.active_turn.external_turn_id = None;

        assert!(pump.push_stdout_chunk(b"{}\n{}\n", 12).await.unwrap());
        assert!(pump.drain_stdout(13).await.unwrap());
        assert_eq!(
            pump.intent
                .active_turn
                .external_turn_id
                .as_ref()
                .map(ExternalId::as_str),
            Some("external-turn")
        );
        let state = shared.0.lock().unwrap();
        assert_eq!(state.durable_batches.len(), 1);
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [DurableAdapterEvent::Item {
                external_item_id,
                ..
            }] if external_item_id.as_str() == "first-item"
        ));
    });
}

#[test]
fn store_minted_turn_identity_starts_without_an_external_alias() {
    let intent = ActiveTurnIntent::store_minted(turn("native-authority")).unwrap();
    assert_eq!(intent.turn_id, turn("native-authority"));
    assert_eq!(intent.client_message_id.as_str(), "turn-native-authority");
    assert_eq!(intent.external_turn_id, None);
}

#[test]
fn steer_acknowledgment_waits_for_the_exact_response_and_rejects_late_ids() {
    runtime().block_on(async {
        let (mut pump, _) = build_pump(vec![
            owned(
                vec![AdapterEvent::SteerResponse {
                    request_id: 99,
                    accepted: true,
                }],
                Vec::new(),
            ),
            owned(
                vec![AdapterEvent::SteerResponse {
                    request_id: 1,
                    accepted: false,
                }],
                Vec::new(),
            ),
        ]);
        let (_, request_id) = pump
            .queue_steer(
                Prompt::new("prompt", "Change direction").unwrap(),
                RequiredText::new("client", "steer-one").unwrap(),
            )
            .unwrap();
        assert_eq!(request_id, 1);
        let mut transport = CountingTransport::default();
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Written
        );
        assert_eq!(pump.take_steer_response(request_id), None);
        pump.push_stdout_chunk(b"{}\n", 1).await.unwrap();
        assert_eq!(pump.take_steer_response(request_id), None);
        pump.push_stdout_chunk(b"{}\n", 2).await.unwrap();
        assert_eq!(pump.take_steer_response(request_id), Some(false));
        assert_eq!(pump.take_steer_response(request_id), None);
    });
}

#[test]
fn queue_backpressure_and_write_evidence_are_distinct() {
    let (mut pump, shared) = pump_with_queue(Vec::new(), queue_with(1, 64, 0, 0));
    assert_eq!(
        pump.queue_command(AdapterCommand::Initialize).unwrap(),
        QueueDisposition::Queued
    );
    assert!(matches!(
        pump.queue_command(AdapterCommand::Initialize),
        Err(AdapterPumpError::Backpressure)
    ));
    let mut transport = ScriptTransport(VecDeque::from([FrameWriteOutcome::ZeroByteFailure]));
    assert_eq!(
        pump.flush_one(&mut transport).unwrap(),
        FlushDisposition::ZeroBytes
    );
    pump.queue_command(AdapterCommand::Initialize).unwrap();
    let mut complete = ScriptTransport(VecDeque::from([FrameWriteOutcome::Complete]));
    assert_eq!(
        pump.flush_one(&mut complete).unwrap(),
        FlushDisposition::Written
    );
    assert_eq!(
        shared.0.lock().unwrap().resolutions,
        [
            EgressResolution::Queued,
            EgressResolution::QueueRejected,
            EgressResolution::WriteZeroBytes,
            EgressResolution::Queued,
            EgressResolution::Written
        ]
    );

    let (mut pump, shared) = build_pump(Vec::new());
    pump.queue_command(AdapterCommand::Initialize).unwrap();
    let mut transport = ScriptTransport(VecDeque::from([FrameWriteOutcome::DeliveryUnknown {
        bytes_written: 2,
    }]));
    assert_eq!(
        pump.flush_one(&mut transport).unwrap(),
        FlushDisposition::DeliveryUnknown
    );
    assert_eq!(
        shared.0.lock().unwrap().resolutions.last(),
        Some(&EgressResolution::DeliveryUnknown)
    );
    assert!(pump.teardown_required());
}

#[test]
fn delivery_unknown_reports_once_then_rejects_every_later_operation() {
    runtime().block_on(async {
        let (mut pump, _) = build_pump(Vec::new());
        pump.queue_command(AdapterCommand::Initialize).unwrap();
        let mut unknown = ScriptTransport(VecDeque::from([FrameWriteOutcome::DeliveryUnknown {
            bytes_written: 1,
        }]));
        assert_eq!(
            pump.flush_one(&mut unknown).unwrap(),
            FlushDisposition::DeliveryUnknown
        );
        assert!(pump.teardown_required());
        assert!(matches!(
            pump.queue_command(AdapterCommand::Initialize),
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.flush_one(&mut unknown),
            Err(AdapterPumpError::TeardownRequired(_))
        ));
    });
}

#[test]
fn permission_ingress_journals_a_request_and_waits_for_a_later_decision() {
    runtime().block_on(async {
        let event = AdapterEvent::PermissionRequest {
            turn_id: identity("turn-envelope"),
            item_id: identity("permission-item"),
            external_request_id: ExternalId::new("permissionRequest", "request-external").unwrap(),
            payload: permission(),
            request_payload_digest: [1; 32],
        };
        let (mut pump, shared) = build_pump(vec![owned(vec![event], Vec::new())]);
        pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        let state = shared.0.lock().unwrap();
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [DurableAdapterEvent::PermissionRequest { intent, now_millis: 20 }]
                if intent.binding_digest == "07".repeat(32)
                    && intent.session_id == session("one")
                    && intent.turn_id == turn("one")
                    && intent.runtime_epoch == RuntimeEpoch::new(1).unwrap()
                    && intent.request_id.as_str().starts_with("permission:")
                    && intent.request_id.as_str() != "request-external"
                    && intent.external_request_id.as_str() == "request-external"
        ));
        assert!(state.request_states.is_empty());
        assert!(state.commands.is_empty());
        drop(state);
        let mut transport = CountingTransport::default();
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Idle
        );
        assert_eq!(transport.0, 0);
    });
}

fn permission_id_for_binding_session(
    binding_digest: [u8; 32],
    session_name: &str,
    external_request: &str,
) -> (SageServerRequestId, ExternalId) {
    let mut item_id = identity("permission-item");
    item_id.binding_digest = binding_digest;
    item_id.session_id = session(session_name);
    let mut turn_id = identity("turn-envelope");
    turn_id.binding_digest = binding_digest;
    turn_id.session_id = session(session_name);
    let event = AdapterEvent::PermissionRequest {
        turn_id,
        item_id,
        external_request_id: ExternalId::new("permissionRequest", external_request).unwrap(),
        payload: permission(),
        request_payload_digest: [1; 32],
    };
    let mut intent = session_intent();
    intent.binding_digest = binding_digest;
    intent.session_id = session(session_name);
    let (mut pump, shared) = pump_configured_for_scope(
        vec![owned(vec![event], Vec::new())],
        VecDeque::new(),
        VecDeque::new(),
        queue_with(
            LIMITS.queues.egress_frames as usize,
            LIMITS.queues.egress_bytes as usize,
            LIMITS.queues.egress_control_frames_inside_total as usize,
            LIMITS.queues.egress_control_bytes_inside_total as usize,
        ),
        intent,
    );
    runtime()
        .block_on(pump.push_stdout_chunk(b"{}\n", 20))
        .unwrap();
    let state = shared.0.lock().unwrap();
    match &state.durable_batches[0][0] {
        DurableAdapterEvent::PermissionRequest { intent, .. } => (
            intent.request_id.clone(),
            intent.external_request_id.clone(),
        ),
        _ => panic!("permission request must be durable"),
    }
}

#[test]
fn claude_reused_wire_permission_id_is_distinct_across_sessions() {
    let first = permission_id_for_binding_session([0x11; 32], "claude-one", "string:1");
    let second = permission_id_for_binding_session([0x11; 32], "claude-two", "string:1");
    assert_ne!(first.0, second.0);
    assert_eq!(first.1.as_str(), "string:1");
    assert_eq!(second.1.as_str(), "string:1");
}

#[test]
fn codex_reused_wire_permission_id_is_distinct_across_sessions() {
    let first = permission_id_for_binding_session([0x22; 32], "codex-one", "number:0");
    let second = permission_id_for_binding_session([0x22; 32], "codex-two", "number:0");
    assert_ne!(first.0, second.0);
    assert_eq!(first.1.as_str(), "number:0");
    assert_eq!(second.1.as_str(), "number:0");
}

async fn assert_mandatory_deny_egress(
    item_id: &str,
    request_id: &str,
    deny_id: &str,
    at: i64,
    check_settle_at: Option<i64>,
) {
    let event = AdapterEvent::PermissionRequest {
        turn_id: identity("turn-envelope"),
        item_id: identity(item_id),
        external_request_id: ExternalId::new("permissionRequest", request_id).unwrap(),
        payload: permission(),
        request_payload_digest: [1; 32],
    };
    let make_deny = || {
        AdapterEgress::new(
            OutboundFrame::new(br#"{\"result\":{\"decision\":\"decline\"}}"#.to_vec()).unwrap(),
            EgressToken::mandatory_deny(
                ExternalId::new("permissionRequest", deny_id).unwrap(),
                false,
            ),
        )
    };
    let (mut pump, shared) = build_pump(vec![owned(vec![event], vec![make_deny()])]);
    pump.push_stdout_chunk(b"{}\n", at).await.unwrap();
    let (persisted_request, journaled, no_resolutions) = {
        let state = shared.0.lock().unwrap();
        (
            matches!(
                state.durable_batches[0].as_slice(),
                [DurableAdapterEvent::PermissionRequest { .. }]
            ),
            state.log == ["journal", "publish"],
            state.resolutions.is_empty(),
        )
    };
    assert!(persisted_request);
    assert!(journaled);
    assert!(no_resolutions);
    pump.enqueue(make_deny()).unwrap();
    let mut transport = CountingTransport::default();
    assert_eq!(
        pump.flush_one(&mut transport).unwrap(),
        FlushDisposition::Written
    );
    assert_eq!(transport.0, 1);
    assert!(!pump.teardown_required());
    if let Some(settle_at) = check_settle_at {
        assert!(!pump.settle_written_permission(settle_at).await.unwrap());
    }
}

#[test]
fn permission_request_ignores_an_unpaired_mandatory_deny_egress() {
    runtime().block_on(assert_mandatory_deny_egress(
        "permission-item",
        "request-external",
        "leftover-deny",
        20,
        None,
    ));
}

#[test]
fn ask_does_not_invoke_the_adapter_or_write_a_harness_byte() {
    runtime().block_on(async {
        let (mut pump, shared) = permission_pump();
        pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        let request_id = permission_request_id(&shared);

        pump.resolve_permission(
            &request_id,
            sage_acp_protocol::permissions::PermissionDecision::Ask,
            21,
        )
        .await
        .unwrap();

        let mut transport = CountingTransport::default();
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Idle
        );
        assert_eq!(transport.0, 0);
        assert!(shared.0.lock().unwrap().commands.is_empty());
    });
}

#[test]
fn later_deny_resolves_only_after_complete_write() {
    runtime().block_on(async {
        let (mut pump, shared) = permission_pump();
        pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        let request_id = match &shared.0.lock().unwrap().durable_batches[0][0] {
            DurableAdapterEvent::PermissionRequest { intent, .. } => intent.request_id.clone(),
            _ => panic!("permission request must be durable before resolution"),
        };
        pump.resolve_permission(
            &request_id,
            sage_acp_protocol::permissions::PermissionDecision::DENY,
            21,
        )
        .await
        .unwrap();
        let mut transport = ScriptTransport(VecDeque::from([FrameWriteOutcome::Complete]));
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Written
        );
        assert!(pump.settle_written_permission(22).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(
            state.request_states,
            [
                ServerRequestState::DeclineCommitted,
                ServerRequestState::ResponseQueued,
                ServerRequestState::ResolvedDeclined
            ]
        );
        assert_eq!(state.commands, ["permission"]);
        assert_eq!(state.resolved_request_ids, ["external-request"]);
    });
}

#[test]
fn mandatory_deny_state_failures_block_or_tear_down_at_the_exact_boundary() {
    runtime().block_on(async {
        let (mut queue_failure, shared) = permission_pump();
        queue_failure.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        let request_id = permission_request_id(&shared);
        shared.0.lock().unwrap().permission_failure = Some((
            ServerRequestState::ResponseQueued,
            PumpJournalError::Rejected(super::batch_journal::JournalRejectReason::Other),
        ));
        assert!(matches!(
            queue_failure
                .resolve_permission(
                    &request_id,
                    sage_acp_protocol::permissions::PermissionDecision::DENY,
                    21,
                )
                .await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        let mut queued = CountingTransport::default();
        assert!(matches!(
            queue_failure.flush_one(&mut queued),
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert_eq!(queued.0, 0);
        assert_eq!(
            shared.0.lock().unwrap().request_states,
            [ServerRequestState::DeclineCommitted]
        );

        let (mut resolution_failure, shared) = permission_pump();
        resolution_failure
            .push_stdout_chunk(b"{}\n", 20)
            .await
            .unwrap();
        let request_id = permission_request_id(&shared);
        resolution_failure
            .resolve_permission(
                &request_id,
                sage_acp_protocol::permissions::PermissionDecision::DENY,
                21,
            )
            .await
            .unwrap();
        let mut written = CountingTransport::default();
        assert_eq!(
            resolution_failure.flush_one(&mut written).unwrap(),
            FlushDisposition::Written
        );
        shared.0.lock().unwrap().permission_failure = Some((
            ServerRequestState::ResolvedDeclined,
            PumpJournalError::Rejected(super::batch_journal::JournalRejectReason::Other),
        ));
        assert!(matches!(
            resolution_failure.settle_written_permission(21).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert_eq!(written.0, 1);
        assert_eq!(
            shared.0.lock().unwrap().request_states,
            [
                ServerRequestState::DeclineCommitted,
                ServerRequestState::ResponseQueued
            ]
        );
    });
}

#[test]
fn paired_deny_ingress_does_not_tear_down_the_common_pump() {
    runtime().block_on(assert_mandatory_deny_egress(
        "external-request",
        "external-request",
        "external-request",
        1,
        Some(2),
    ));
}

fn cancel_turn_one(
    pump: &mut AdapterPump<FakeAdapter, FakeJournal, Mapper>,
    session_name: &str,
) -> Result<QueueDisposition, AdapterPumpError> {
    pump.queue_cancel_notification(
        &session(session_name),
        RuntimeEpoch::new(1).unwrap(),
        &turn("one"),
        &message(),
    )
}

#[test]
fn cancellation_requires_the_exact_live_turn_tuple() {
    let (mut pump, shared) = build_pump(Vec::new());
    assert!(matches!(
        cancel_turn_one(&mut pump, "foreign"),
        Err(AdapterPumpError::NoActiveTurn)
    ));
    assert!(shared.0.lock().unwrap().commands.is_empty());
    assert_eq!(
        cancel_turn_one(&mut pump, "one").unwrap(),
        QueueDisposition::Queued
    );
    assert_eq!(shared.0.lock().unwrap().commands, ["cancel"]);
}

#[test]
fn a_cancel_for_a_turn_the_harness_has_not_named_is_held_by_the_adapter() {
    let (mut pump, shared) = build_pump(Vec::new());
    shared.0.lock().unwrap().turn_unnamed = true;
    assert_eq!(
        cancel_turn_one(&mut pump, "one").unwrap(),
        QueueDisposition::Deferred
    );
    assert!(shared.0.lock().unwrap().commands.is_empty());
    let mut transport = CountingTransport::default();
    assert_eq!(
        pump.flush_one(&mut transport).unwrap(),
        FlushDisposition::Idle
    );
}

#[test]
fn data_saturation_reserves_the_control_lane_for_cancel() {
    let (mut pump, shared) = pump_with_queue(Vec::new(), queue_with(2, 128, 1, 64));
    pump.queue_command(AdapterCommand::Initialize).unwrap();
    assert!(matches!(
        pump.queue_command(AdapterCommand::Initialize),
        Err(AdapterPumpError::Backpressure)
    ));
    assert_eq!(
        cancel_turn_one(&mut pump, "one").unwrap(),
        QueueDisposition::Queued
    );
    assert_eq!(
        shared.0.lock().unwrap().commands,
        ["command", "command", "cancel"]
    );
}

#[test]
fn cancellation_is_rejected_after_the_durable_terminal() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![owned(
            vec![terminal(TurnState::Completed)],
            Vec::new(),
        )]);
        pump.push_stdout_chunk(b"{}\n", 1).await.unwrap();
        assert!(matches!(
            cancel_turn_one(&mut pump, "one"),
            Err(AdapterPumpError::NoActiveTurn)
        ));
        assert!(shared.0.lock().unwrap().commands.is_empty());
    });
}

#[test]
fn unknown_commit_and_projection_recovery_are_typed_fail_closed_boundaries() {
    runtime().block_on(async {
        let (mut pump, shared) = pump_configured(
            vec![owned(vec![item("one")], Vec::new())],
            VecDeque::from([Err(PumpJournalError::CommitUnknown)]),
            VecDeque::new(),
            queue_with(8, 1024, 2, 256),
        );
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::Journal(PumpJournalError::CommitUnknown))
        ));
        assert!(pump.teardown_required());
        assert_eq!(shared.0.lock().unwrap().log, ["journal"]);

        let (mut pump, shared) = pump_configured(
            vec![owned(vec![item("one")], Vec::new())],
            VecDeque::new(),
            VecDeque::from([Ok(ProjectionPublishStatus::RecoveryRequired)]),
            queue_with(8, 1024, 2, 256),
        );
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::RecoveryRequired)
        ));
        assert_eq!(shared.0.lock().unwrap().log, ["journal", "publish"]);

        let (mut pump, _) = pump_configured(
            vec![owned(vec![item("one")], Vec::new())],
            VecDeque::new(),
            VecDeque::from([Ok(ProjectionPublishStatus::BootstrapRequired)]),
            queue_with(8, 1024, 2, 256),
        );
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::BootstrapRequired)
        ));

        let (mut pump, _) = pump_configured(
            vec![owned(vec![terminal(TurnState::Completed)], Vec::new())],
            VecDeque::new(),
            VecDeque::from([Ok(ProjectionPublishStatus::RecoveryRequired)]),
            queue_with(8, 1024, 2, 256),
        );
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::RecoveryRequired)
        ));
        assert!(!pump.completed_turn_ready());
        let durable = pump
            .latest_durable_turn_cursor()
            .expect("terminal commit proof survives publication failure");
        assert_eq!(durable.turn_id(), &turn("one"));
        assert_eq!(durable.state(), TurnState::Completed);
    });
}

#[test]
fn rejected_config_mutation_is_nonfatal_and_pump_remains_usable() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![owned(vec![item("after-rejection")], Vec::new())]);
        shared.0.lock().unwrap().ingest_error = Some(AdapterRuntimeError::ConfigMutationRejected);

        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::Refused(NonfatalRefusal::ConfigMutation))
        ));
        assert!(!pump.teardown_required());

        assert!(pump.push_stdout_chunk(b"{}\n", 2).await.unwrap());
        assert!(!pump.teardown_required());
        assert!(matches!(
            shared.0.lock().unwrap().durable_batches.as_slice(),
            [batch] if matches!(batch.as_slice(), [DurableAdapterEvent::Item { .. }])
        ));
    });
}

#[test]
fn idle_config_rejection_drains_following_frame_and_stays_aligned() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![
            owned(vec![terminal(TurnState::Completed)], Vec::new()),
            owned(vec![AdapterEvent::IgnoredLate], Vec::new()),
            owned(vec![AdapterEvent::IgnoredLate], Vec::new()),
        ]);
        pump.push_stdout_chunk(b"{}\n", 1).await.unwrap();
        let mut parts = match pump.try_into_completed_parts() {
            Ok(parts) => parts,
            Err(_) => panic!("completed parts"),
        };
        shared.0.lock().unwrap().ingest_error = Some(AdapterRuntimeError::ConfigMutationRejected);

        assert!(matches!(
            parts
                .accept_idle_stdout_chunk(b"{}\n{}\n", 2, &mut CaptureTransport(Vec::new()))
                .await,
            Err(AdapterPumpError::Refused(NonfatalRefusal::ConfigMutation))
        ));
        assert!(parts.idle_frame_aligned());

        assert!(
            parts
                .accept_idle_stdout_chunk(b"{}\n", 3, &mut CaptureTransport(Vec::new()))
                .await
                .is_ok()
        );
        assert!(parts.idle_frame_aligned());
    });
}

#[test]
fn consumed_failures_and_protocol_violations_latch_teardown() {
    runtime().block_on(async {
        let (mut pump, _) = pump_configured(
            vec![owned(vec![item("one")], Vec::new())],
            VecDeque::from([Err(PumpJournalError::Rejected(
                super::batch_journal::JournalRejectReason::Other,
            ))]),
            VecDeque::new(),
            queue_with(8, 1024, 2, 256),
        );
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.queue_command(AdapterCommand::Initialize),
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));

        let (mut pump, _) = build_pump(Vec::new());
        assert!(matches!(
            pump.push_stdout_chunk(b"{]\n", 1).await,
            Err(AdapterPumpError::Frame(_))
        ));
        assert!(matches!(
            pump.queue_command(AdapterCommand::Initialize),
            Err(AdapterPumpError::TeardownRequired(_))
        ));

        let (mut pump, _) = build_pump(Vec::new());
        assert!(matches!(
            pump.push_stdout_chunk(b"{\0}\n", 1).await,
            Err(AdapterPumpError::Frame(_))
        ));
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));

        let (mut pump, shared) = build_pump(Vec::new());
        shared.0.lock().unwrap().ingest_error = Some(AdapterRuntimeError::Frame);
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 1).await,
            Err(AdapterPumpError::Frame(_))
        ));
        assert!(matches!(
            pump.queue_command(AdapterCommand::Initialize),
            Err(AdapterPumpError::TeardownRequired(_))
        ));
    });
}

#[test]
fn readers_preserve_exact_teardown_error_after_latch() {
    runtime().block_on(async {
        let (mut pump, _) = build_pump(Vec::new());
        assert!(matches!(
            pump.push_stdout_chunk(b"{]\n", 1).await,
            Err(AdapterPumpError::Frame(_))
        ));
        assert!(matches!(
            pump.push_stdout_chunk(b"{}\n", 2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.drain_stdout(2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.finish_stdout(2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.push_stdout_chunk_deferred(b"{}\n", 2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.drain_stdout_deferred(2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
        assert!(matches!(
            pump.finish_stdout_deferred(2).await,
            Err(AdapterPumpError::TeardownRequired(_))
        ));
    });
}

#[test]
fn adapter_contract_rejects_count_overflow_before_the_pump() {
    let events = (0..=LIMITS.queues.journal_facts_per_transaction)
        .map(|_| AdapterEvent::Acknowledged)
        .collect();
    assert!(matches!(
        AdapterBatch::new(events, Vec::new()),
        Err(AdapterRuntimeError::BatchCount)
    ));
}

#[test]
fn deferred_snapshots_coalesce_by_identity_and_publish_once() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![
            owned(vec![item_with_payload("one", text("one-a"))], Vec::new()),
            owned(vec![item("two")], Vec::new()),
            owned(vec![item_with_payload("one", text("one-final"))], Vec::new()),
        ]);
        for now in 1..=3 {
            pump.push_stdout_chunk_deferred(b"{}\n", now)
                .await
                .unwrap();
        }
        assert!(shared.0.lock().unwrap().log.is_empty());
        assert!(pump.flush_deferred().await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.log, ["journal", "publish"]);
        assert_eq!(state.durable_batches.len(), 1);
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [
                DurableAdapterEvent::Item { external_item_id: one, payload: NormalizedPayload::Text { text }, .. },
                DurableAdapterEvent::Item { external_item_id: two, .. }
            ] if one.as_str() == "one" && text.as_str() == "one-final" && two.as_str() == "two"
        ));
    });
}

#[test]
fn cursor_tool_lifecycle_coalesces_into_one_item_under_one_external_id() {
    runtime().block_on(async {
        let external = "call-98fc79df-e1f3-4bef-8df7-b01cec8e0fa4-0\nfc_2f34589c-2f13-9b7d-a509-58a49716544b_0";
        let tool_event = |lifecycle, tool_state| AdapterEvent::Item {
            id: identity(external),
            lifecycle,
            tool_state: Some(tool_state),
            payload: NormalizedPayload::ToolCall {
                execution: Default::default(),
                category: ToolCategory::Read,
                label: SafeText::new("label", "read").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: Default::default(),
                command_activity: Default::default(),
            },
        };
        let (mut pump, shared) = build_pump(vec![
            owned(
                vec![tool_event(ItemLifecycle::Started, ToolState::Pending)],
                Vec::new(),
            ),
            owned(
                vec![tool_event(ItemLifecycle::Streaming, ToolState::InProgress)],
                Vec::new(),
            ),
            owned(
                vec![tool_event(ItemLifecycle::Completed, ToolState::Completed)],
                Vec::new(),
            ),
        ]);
        for now in 1..=3 {
            pump.push_stdout_chunk_deferred(b"{}\n", now).await.unwrap();
        }
        assert!(pump.flush_deferred().await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.durable_batches.len(), 1);
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [DurableAdapterEvent::Item {
                external_item_id,
                lifecycle: ItemLifecycle::Completed,
                tool_state: Some(ToolState::Completed),
                payload: NormalizedPayload::ToolCall { .. },
                ..
            }] if external_item_id.as_str() == external
        ));
    });
}

#[test]
fn admitted_file_diff_items_stay_adjacent_to_their_pair() {
    let mut pending = PendingIngress::new();
    pending
        .push(vec![normalized_fact("diff", admitted_diff())], 1, 0)
        .unwrap();
    pending.push(vec![file_pair_fact("diff")], 1, 1).unwrap();
    pending
        .push(vec![normalized_fact("diff", text("late"))], 1, 2)
        .unwrap();
    assert!(matches!(
        pending.take().unwrap().0.as_slice(),
        [
            DurableAdapterEvent::Item {
                payload: NormalizedPayload::FileChangeDiff { .. },
                ..
            },
            DurableAdapterEvent::FilePair { .. },
            DurableAdapterEvent::Item {
                payload: NormalizedPayload::Text { .. },
                ..
            }
        ]
    ));
}

#[test]
fn native_child_identity_survives_a_later_generic_item_update_in_one_window() {
    let mut pending = PendingIngress::new();
    pending
        .push(vec![child_thread_fact("activity", "child-one")], 1, 0)
        .unwrap();
    pending
        .push(
            vec![normalized_fact("activity", collaboration_payload())],
            1,
            1,
        )
        .unwrap();
    assert!(matches!(pending.take().unwrap().0.as_slice(),
        [DurableAdapterEvent::ChildThreadItem { child_thread_id, .. },
         DurableAdapterEvent::Item { external_item_id, .. }]
            if child_thread_id.as_str() == "child-one" && external_item_id.as_str() == "activity"
    ));
}

#[test]
fn native_child_identity_facts_fail_closed_at_batch_capacity() {
    let mut pending = PendingIngress::new();
    for index in 0..LIMITS.queues.journal_facts_per_transaction {
        pending
            .push(
                vec![child_thread_fact(
                    &format!("activity-{index}"),
                    &format!("child-{index}"),
                )],
                1,
                index as i64,
            )
            .unwrap();
    }
    assert!(matches!(
        pending.push(
            vec![child_thread_fact("activity-over", "child-over")],
            1,
            129
        ),
        Err(AdapterPumpError::BatchCapacity)
    ));
    assert_eq!(
        pending.take().unwrap().0.len(),
        LIMITS.queues.journal_facts_per_transaction as usize
    );
}

#[test]
fn deferred_usage_snapshots_coalesce_on_one_turn_scoped_identity() {
    runtime().block_on(async {
        let usage = |input_tokens, context_window| AdapterEvent::Usage {
            turn_id: identity("external-turn"),
            payload: NormalizedPayload::Usage {
                input_tokens,
                output_tokens: 2,
                context_window,
            },
        };
        let (mut pump, shared) = build_pump(vec![
            owned(vec![usage(3, Some(272_000))], Vec::new()),
            owned(vec![usage(8, None)], Vec::new()),
        ]);
        pump.push_stdout_chunk_deferred(b"{}\n", 1).await.unwrap();
        pump.push_stdout_chunk_deferred(b"{}\n", 2).await.unwrap();
        assert!(pump.flush_deferred().await.unwrap());

        let state = shared.0.lock().unwrap();
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [DurableAdapterEvent::UsageSnapshot {
                input_tokens: 8,
                output_tokens: 2,
                context_window: None,
                ..
            }]
        ));
    });
}

#[test]
fn deferred_deadline_and_terminal_flush_without_polling_or_reordering() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![
            owned(vec![terminal(TurnState::Running), item("one")], Vec::new()),
            owned(
                vec![
                    terminal(TurnState::WaitingTool),
                    item_with_payload("one", text("after-wait")),
                ],
                Vec::new(),
            ),
            owned(vec![terminal(TurnState::Completed)], Vec::new()),
        ]);
        pump.push_stdout_chunk_deferred(b"{}\n", 100).await.unwrap();
        pump.push_stdout_chunk_deferred(b"{}\n", 101).await.unwrap();
        assert_eq!(pump.next_deferred_flush_deadline_millis(), Some(150));
        assert!(!pump.flush_deferred_if_needed(149).await.unwrap());
        assert!(pump.flush_deferred_if_needed(150).await.unwrap());
        pump.push_stdout_chunk_deferred(b"{}\n", 151).await.unwrap();
        assert!(pump.completed_turn_ready());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.durable_batches.len(), 2);
        assert!(matches!(
            state.durable_batches[0].as_slice(),
            [
                DurableAdapterEvent::Turn { state: TurnState::Running, .. },
                DurableAdapterEvent::Item { .. },
                DurableAdapterEvent::Turn { state: TurnState::WaitingTool, .. },
                DurableAdapterEvent::Item { payload: NormalizedPayload::Text { text }, .. }
            ] if text.as_str() == "after-wait"
        ));
    });
}

#[test]
fn pending_actual_bytes_are_exact_and_one_identity_coalesces_across_kinds() {
    let maximum = LIMITS.queues.journal_bytes_per_transaction as usize;
    let fact = normalized_fact("same", text("one"));
    let mut exact = PendingIngress::new();
    assert!(!exact.would_exceed(std::slice::from_ref(&fact), maximum));
    exact.push(vec![fact], maximum, 0).unwrap();
    assert_eq!(exact.take().unwrap().1, maximum);

    let plus_one = normalized_fact("same", text("one"));
    assert!(PendingIngress::new().would_exceed(std::slice::from_ref(&plus_one), maximum + 1));

    let mut identities = PendingIngress::new();
    identities
        .push(vec![normalized_fact("same", text("text"))], 1, 0)
        .unwrap();
    identities
        .push(
            vec![normalized_fact(
                "same",
                NormalizedPayload::ToolCall {
                    execution: Default::default(),
                    category: ToolCategory::Other,
                    label: SafeText::new("label", "tool").unwrap(),
                    input_summary: None,
                    output_summary: None,
                    locations: Default::default(),
                    command_activity: Default::default(),
                },
            )],
            1,
            1,
        )
        .unwrap();
    assert_eq!(identities.take().unwrap().0.len(), 1);
}

#[test]
fn completed_turn_handoff_rebinds_without_dropping_session_authority() {
    runtime().block_on(async {
        let (mut pump, _) = build_pump(vec![owned(
            vec![terminal(TurnState::Completed)],
            Vec::new(),
        )]);
        pump.push_stdout_chunk_deferred(b"{}\n", 1).await.unwrap();
        let mut parts = pump.try_into_completed_parts().ok().unwrap();
        parts.journal.allow_rebind = false;
        let (mut parts, error) = *parts
            .bind_turn(next_turn())
            .err()
            .expect("rebind refusal retains parts");
        assert!(matches!(
            error,
            AdapterPumpError::Journal(PumpJournalError::Rejected(_))
        ));
        parts.journal.allow_rebind = true;
        let next = parts.bind_turn(next_turn()).ok().unwrap();
        assert!(!next.teardown_required());
    });
}

#[test]
fn completed_turn_handoff_keeps_synthetic_item_identity_unique() {
    runtime().block_on(async {
        let (mut pump, shared) = build_pump(vec![
            owned(vec![unsupported()], Vec::new()),
            owned(vec![terminal(TurnState::Completed)], Vec::new()),
            owned(vec![unsupported()], Vec::new()),
        ]);
        pump.push_stdout_chunk_deferred(b"{}\n", 1).await.unwrap();
        pump.push_stdout_chunk_deferred(b"{}\n", 2).await.unwrap();
        let parts = pump.try_into_completed_parts().ok().unwrap();
        let mut next = parts.bind_turn(next_turn()).ok().unwrap();
        next.push_stdout_chunk_deferred(b"{}\n", 3).await.unwrap();

        let state = shared.0.lock().unwrap();
        let identities = state
            .durable_batches
            .iter()
            .flat_map(|batch| batch.iter())
            .filter_map(|event| match event {
                DurableAdapterEvent::RuntimePayload {
                    external_item_id, ..
                } => Some(external_item_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(identities, ["sage-runtime-1-1", "sage-runtime-1-2"]);
    });
}

#[derive(Clone, Copy)]
enum PreambleExpectation {
    Skipped,
    Frame,
    FrameError,
}

async fn assert_preamble_sequence(
    batches: Vec<AdapterBatch>,
    steps: &[(&[u8], i64, PreambleExpectation)],
) {
    let (mut pump, _shared) = build_pump(batches);
    for (chunk, at, expected) in steps {
        let result = pump.push_stdout_chunk(chunk, *at).await;
        match expected {
            PreambleExpectation::Skipped => assert!(matches!(result, Ok(false))),
            PreambleExpectation::Frame => assert!(matches!(result, Ok(true))),
            PreambleExpectation::FrameError => {
                assert!(matches!(result, Err(AdapterPumpError::Frame(_))))
            }
        }
    }
}

#[test]
fn stdout_preamble_is_skipped_only_before_the_first_frame_and_stays_fatal_after_it() {
    runtime().block_on(assert_preamble_sequence(
        vec![owned(vec![item("item-one")], Vec::new())],
        &[
            (
                b"Loaded cached credentials.\n",
                10,
                PreambleExpectation::Skipped,
            ),
            (b"{}\n", 11, PreambleExpectation::Frame),
            (
                b"Loaded cached credentials.\n",
                12,
                PreambleExpectation::FrameError,
            ),
        ],
    ));
}

#[test]
fn stdout_preamble_stops_being_tolerated_past_its_line_bound() {
    runtime().block_on(async {
        let mut steps: Vec<(&[u8], i64, PreambleExpectation)> = (0..STDOUT_PREAMBLE_MAX_LINES)
            .map(|line| {
                (
                    b"Loaded cached credentials.\n".as_slice(),
                    i64::from(line),
                    PreambleExpectation::Skipped,
                )
            })
            .collect();
        steps.push((
            b"Loaded cached credentials.\n",
            100,
            PreambleExpectation::FrameError,
        ));
        assert_preamble_sequence(vec![owned(vec![item("item-one")], Vec::new())], &steps).await;
    });
}

#[test]
fn malformed_json_is_never_mistaken_for_stdout_preamble() {
    runtime().block_on(async {
        for malformed in [
            b"{]\n".as_slice(),
            b"[}\n".as_slice(),
            b"  {oops}\n".as_slice(),
        ] {
            assert_preamble_sequence(
                Vec::new(),
                &[(malformed, 10, PreambleExpectation::FrameError)],
            )
            .await;
        }
    });
}

#[test]
fn stdout_preamble_stops_being_tolerated_past_its_byte_bound() {
    runtime().block_on(async {
        let mut line = "x".repeat(STDOUT_PREAMBLE_MAX_BYTES / 2 + 1);
        line.push('\n');
        assert_preamble_sequence(
            vec![owned(vec![item("item-one")], Vec::new())],
            &[
                (line.as_bytes(), 10, PreambleExpectation::Skipped),
                (line.as_bytes(), 11, PreambleExpectation::FrameError),
            ],
        )
        .await;
    });
}

fn build_pump(
    batches: Vec<AdapterBatch>,
) -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    pump_with_queue(
        batches,
        queue_with(
            LIMITS.queues.egress_frames as usize,
            LIMITS.queues.egress_bytes as usize,
            LIMITS.queues.egress_control_frames_inside_total as usize,
            LIMITS.queues.egress_control_bytes_inside_total as usize,
        ),
    )
}

fn permission_pump() -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    let event = AdapterEvent::PermissionRequest {
        turn_id: identity("turn-envelope"),
        item_id: identity("external-request"),
        external_request_id: ExternalId::new("permissionRequest", "external-request").unwrap(),
        payload: permission(),
        request_payload_digest: [1; 32],
    };
    build_pump(vec![owned(vec![event], Vec::new())])
}

fn permission_request_id(shared: &Shared) -> SageServerRequestId {
    match &shared.0.lock().unwrap().durable_batches[0][0] {
        DurableAdapterEvent::PermissionRequest { intent, .. } => intent.request_id.clone(),
        _ => panic!("permission request must be durable before resolution"),
    }
}

fn pump_with_queue(
    batches: Vec<AdapterBatch>,
    queue: ReservedQueue<AdapterEgress>,
) -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    pump_configured(batches, VecDeque::new(), VecDeque::new(), queue)
}

fn pump_configured(
    batches: Vec<AdapterBatch>,
    journal_outcomes: VecDeque<Result<ProjectionRevision, PumpJournalError>>,
    publisher_outcomes: VecDeque<Result<ProjectionPublishStatus, ProjectionPublishError>>,
    queue: ReservedQueue<AdapterEgress>,
) -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    pump_configured_for_scope(
        batches,
        journal_outcomes,
        publisher_outcomes,
        queue,
        session_intent(),
    )
}

fn pump_configured_for_scope(
    batches: Vec<AdapterBatch>,
    journal_outcomes: VecDeque<Result<ProjectionRevision, PumpJournalError>>,
    publisher_outcomes: VecDeque<Result<ProjectionPublishStatus, ProjectionPublishError>>,
    queue: ReservedQueue<AdapterEgress>,
    session_scope: SessionPumpIntent,
) -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    let shared = Shared(Arc::new(Mutex::new(FakeState {
        batches: batches.into(),
        ..FakeState::default()
    })));
    let publisher: Arc<dyn ProjectionPublisher> = Arc::new(FakePublisher {
        shared: shared.clone(),
        outcomes: Mutex::new(publisher_outcomes),
    });
    let pump = AdapterPump::with_queue(
        fake_adapter(shared.clone()),
        FakeJournal {
            shared: shared.clone(),
            outcomes: journal_outcomes,
            allow_rebind: true,
            next_projection: 0,
            turn_id: turn("one"),
            turn_state: TurnState::Sending,
            turn_revision: 1,
        },
        Mapper,
        publisher,
        session_scope.bind_turn(ActiveTurnIntent {
            turn_id: turn("one"),
            external_turn_id: Some(ExternalId::new("turn", "external-turn").unwrap()),
            client_message_id: message(),
        }),
        queue,
    )
    .unwrap();
    (pump, shared)
}

fn owned(events: Vec<AdapterEvent>, egress: Vec<AdapterEgress>) -> AdapterBatch {
    AdapterBatch::new(events, egress).unwrap()
}

fn item(external: &str) -> AdapterEvent {
    item_with_payload(external, text(external))
}

fn item_with_payload(external: &str, payload: NormalizedPayload) -> AdapterEvent {
    AdapterEvent::Item {
        id: identity(external),
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload,
    }
}

fn activity_item(parent_item_id: AdapterIdentity) -> AdapterEvent {
    AdapterEvent::ActivityItem(Box::new(sage_acp_core::AdapterActivityItem {
        activity_id: identity("child-activity"),
        item_id: identity("child-item"),
        parent_activity_id: None,
        parent_item_id,
        activity_kind: RequiredText::new("activityKind", "nativeChild").unwrap(),
        role: ActivityRole::Child,
        activity_lifecycle: ActivityLifecycle::Observed,
        depth: 1,
        observed_sequence: 1,
        provenance: ActivityProvenanceV1 {
            schema_version: SchemaVersionV1,
            source_kind: ActivitySourceKind::Collaboration,
            external_kind: RequiredText::new("externalKind", "nativeChild").unwrap(),
            extension_schema_id: None,
            safe_label: None,
        },
        item_lifecycle: ItemLifecycle::Completed,
        item_tool_state: None,
        payload: text("child text"),
    }))
}

fn normalized_fact(external: &str, payload: NormalizedPayload) -> NormalizedFact {
    NormalizedFact::new(
        DurableAdapterEvent::Item {
            scope: fact_scope(),
            external_item_id: ExternalId::new("item", external).unwrap(),
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
            payload_digest: "digest".into(),
            encoded_payload: None,
            now_millis: 0,
        },
        1,
    )
}

fn collaboration_payload() -> NormalizedPayload {
    NormalizedPayload::Collaboration {
        label: SafeText::new("label", "Worker").unwrap(),
        message: None,
        receiver_labels: Default::default(),
        operation: Some(SafeText::new("operation", "started").unwrap()),
        agent_key: None,
        agent_keys: Default::default(),
        agent_states: Default::default(),
        model: None,
        reasoning_effort: None,
    }
}

fn child_thread_fact(external: &str, child: &str) -> NormalizedFact {
    NormalizedFact::new(
        DurableAdapterEvent::ChildThreadItem {
            scope: fact_scope(),
            external_item_id: ExternalId::new("item", external).unwrap(),
            lifecycle: ItemLifecycle::Started,
            payload: collaboration_payload(),
            payload_digest: "digest".into(),
            child_thread_id: ExternalId::new("child", child).unwrap(),
            now_millis: 0,
        },
        1,
    )
}

fn fact_scope() -> TurnScope {
    TurnScope {
        project_id: SageProjectId::parse("project-one").unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: session("one"),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        turn_id: turn("one"),
        binding_digest: "07".repeat(32),
    }
}

fn file_pair_fact(external: &str) -> NormalizedFact {
    NormalizedFact::new(
        DurableAdapterEvent::FilePair {
            scope: fact_scope(),
            external_item_id: ExternalId::new("item", external).unwrap(),
            old_text: "old".into(),
            new_text: "new".into(),
            now_millis: 0,
        },
        1,
    )
}

fn admitted_diff() -> NormalizedPayload {
    NormalizedPayload::file_admitted(
        sage_acp_protocol::intent::FileChangeFacts {
            resource: SafeResourceLocation::unavailable(UnavailableResourceReason::Missing),
            summary: SafeText::new("summary", "lib.rs").unwrap(),
            additions: Some(1),
            deletions: Some(1),
            operation: sage_acp_protocol::intent::FileChangeOperation::Updated,
        },
        1,
        (3, 3),
        "0a".repeat(32),
    )
}

fn next_turn() -> ActiveTurnIntent {
    ActiveTurnIntent {
        turn_id: turn("two"),
        external_turn_id: Some(ExternalId::new("turn", "external-turn-two").unwrap()),
        client_message_id: RequiredText::new("message", "message-two").unwrap(),
    }
}

fn terminal(state: TurnState) -> AdapterEvent {
    AdapterEvent::Turn {
        id: identity("turn-envelope"),
        state,
    }
}

fn identity(external: &str) -> AdapterIdentity {
    AdapterIdentity {
        binding_digest: [7; 32],
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        session_id: session("one"),
        external_id: ExternalId::new("external", external).unwrap(),
        turn_id: Some(ExternalId::new("turn", "external-turn").unwrap()),
        turn_client_message_id: Some(message()),
    }
}

fn text(value: &str) -> NormalizedPayload {
    NormalizedPayload::Text {
        text: SafeText::new("text", value).unwrap(),
    }
}

fn unsupported() -> AdapterEvent {
    AdapterEvent::Unsupported(NormalizedPayload::Unsupported {
        external_kind: SafeText::new("externalKind", "thread/status/changed").unwrap(),
        summary: SafeText::new("summary", "Unsupported Codex event").unwrap(),
    })
}

fn permission() -> NormalizedPayload {
    NormalizedPayload::PermissionRequest {
        user_input: None,
        category: ToolCategory::Other,
        summary: SafeText::new("summary", "denied by policy").unwrap(),
        always_allow_scopes: Default::default(),
        accepts_deny_reason: false,
        offered_option_kinds: None,
        reason: None,
    }
}

fn session_intent() -> SessionPumpIntent {
    SessionPumpIntent {
        binding_digest: [7; 32],
        project_id: SageProjectId::parse("project-one").unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: session("one"),
        external_session_id: ExternalId::new("session", "external-session").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

fn session(value: &str) -> SageAgentSessionId {
    SageAgentSessionId::parse(format!("session-{value}")).unwrap()
}

fn turn(value: &str) -> SageTurnId {
    SageTurnId::parse(format!("turn-{value}")).unwrap()
}

fn message() -> RequiredText<512> {
    RequiredText::new("message", "message-one").unwrap()
}

fn revision(value: u64) -> ProjectionRevision {
    ProjectionRevision::new(value).unwrap()
}

fn queue_with(
    total_count: usize,
    total_bytes: usize,
    control_count: usize,
    control_bytes: usize,
) -> ReservedQueue<AdapterEgress> {
    ReservedQueue::new(total_count, total_bytes, control_count, control_bytes).unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[path = "agent_write_tests.rs"]
mod agent_write_tests;

#[path = "harness_turn_tests.rs"]
mod harness_turn_tests;

#[path = "cancel_tests.rs"]
mod cancel_tests;

#[path = "child_binding_tests.rs"]
mod child_binding_tests;

#[path = "child_store_tests.rs"]
mod child_store_tests;

#[path = "completion_tests.rs"]
mod completion_tests;

#[path = "idle_egress_tests.rs"]
mod idle_egress_tests;

#[path = "pi_fork_tests.rs"]
mod pi_fork_tests;

#[path = "sign_in_tests.rs"]
mod sign_in_tests;

#[path = "codex_failure_tests.rs"]
mod codex_failure_tests;

#[path = "steer_journal_tests.rs"]
mod steer_journal_tests;

#[path = "terminal_error_tests.rs"]
mod terminal_error_tests;

#[path = "undo_control_tests.rs"]
mod undo_control_tests;

fn question_pump(
    auto_resolution_ms: Option<u64>,
) -> (AdapterPump<FakeAdapter, FakeJournal, Mapper>, Shared) {
    let request = serde_json::from_value(serde_json::json!({
        "questions": [{"id": "q", "header": "Q", "question": "Which?"}],
        "autoResolutionMs": auto_resolution_ms
    }))
    .unwrap();
    let event = AdapterEvent::PermissionRequest {
        turn_id: identity("turn-envelope"),
        item_id: identity("external-request"),
        external_request_id: ExternalId::new("permissionRequest", "external-request").unwrap(),
        payload: NormalizedPayload::PermissionRequest {
            category: ToolCategory::Other,
            summary: SafeText::new("summary", "Answer the agent's questions").unwrap(),
            always_allow_scopes: Default::default(),
            accepts_deny_reason: false,
            offered_option_kinds: None,
            reason: None,
            user_input: Some(Box::new(request)),
        },
        request_payload_digest: [1; 32],
    };
    build_pump(vec![owned(vec![event], Vec::new())])
}

#[test]
fn an_expired_question_declines_itself_exactly_like_a_cancel() {
    runtime().block_on(async {
        let (mut pump, shared) = question_pump(Some(1_000));
        pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        assert_eq!(pump.next_auto_resolution_deadline_millis(), Some(1_020));
        assert!(!pump.auto_resolve_due(1_019).await.unwrap());
        assert!(shared.0.lock().unwrap().commands.is_empty());

        assert!(pump.auto_resolve_due(1_020).await.unwrap());
        assert_eq!(pump.next_auto_resolution_deadline_millis(), None);
        let mut transport = ScriptTransport(VecDeque::from([FrameWriteOutcome::Complete]));
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Written
        );
        assert!(pump.settle_written_permission(1_021).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(
            state.request_states,
            [
                ServerRequestState::DeclinePending,
                ServerRequestState::DeclineCommitted,
                ServerRequestState::ResponseQueued,
                ServerRequestState::ResolvedDeclined
            ]
        );
        assert_eq!(state.commands, ["permission"]);
    });
}

#[test]
fn a_question_the_user_answered_first_keeps_the_answer_when_its_window_passes() {
    runtime().block_on(async {
        let (mut pump, shared) = question_pump(Some(1_000));
        pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        let request_id = permission_request_id(&shared);
        shared.0.lock().unwrap().permission_failure = Some((
            ServerRequestState::DeclinePending,
            PumpJournalError::Rejected(super::batch_journal::JournalRejectReason::Other),
        ));
        assert!(!pump.auto_resolve_due(1_020).await.unwrap());
        assert!(!pump.teardown_required());
        assert!(shared.0.lock().unwrap().commands.is_empty());

        let answers = serde_json::from_value(serde_json::json!([
            {"questionId": "q", "text": "this one"}
        ]))
        .unwrap();
        pump.resolve_permission(
            &request_id,
            sage_acp_protocol::permissions::PermissionDecision::Answer(answers),
            1_021,
        )
        .await
        .unwrap();
        assert!(!pump.auto_resolve_due(5_000).await.unwrap());
        let state = shared.0.lock().unwrap();
        assert_eq!(
            state.request_states,
            [
                ServerRequestState::AllowCommitted,
                ServerRequestState::ResponseQueued
            ]
        );
        assert_eq!(state.commands, ["permission"]);
    });
}

#[test]
fn approvals_and_questions_without_a_window_never_resolve_themselves() {
    runtime().block_on(async {
        for (mut pump, shared) in [permission_pump(), question_pump(None)] {
            pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
            assert_eq!(pump.next_auto_resolution_deadline_millis(), None);
            assert!(!pump.auto_resolve_due(i64::MAX).await.unwrap());
            assert!(shared.0.lock().unwrap().request_states.is_empty());
        }
    });
}

#[path = "codex_server_request_tests.rs"]
mod codex_server_request_tests;

#[cfg(feature = "fixture")]
#[path = "codex_user_input_journey_tests.rs"]
mod codex_user_input_journey_tests;

#[path = "session_event_tests.rs"]
mod session_event_tests;

#[test]
fn a_prompt_frame_takes_its_reserve_while_the_data_lane_is_full() {
    let (mut pump, shared) = pump_with_queue(Vec::new(), super::egress::queue().unwrap());
    let frame = |bytes: usize, prompt: bool| {
        let mut payload = b"{\"x\":\"".to_vec();
        payload.resize(bytes - 2, b'a');
        payload.extend_from_slice(b"\"}");
        let frame = if prompt {
            OutboundFrame::new_prompt(payload)
        } else {
            OutboundFrame::new(payload)
        };
        AdapterEgress::new(frame.unwrap(), EgressToken::request(1))
    };
    let largest = LIMITS.wire.frame_bytes as usize;
    let mut queued = 0;
    while pump.enqueue(frame(largest, false)).is_ok() {
        queued += 1;
    }
    assert!(queued >= 1);
    assert!(matches!(
        pump.enqueue(frame(largest, false)),
        Err(AdapterPumpError::Backpressure)
    ));

    let prompt = sage_core::limits::PROMPT_FRAME_BYTES;
    assert_eq!(
        pump.enqueue(frame(prompt, true)).unwrap(),
        QueueDisposition::Queued
    );
    assert!(!pump.teardown_required());
    assert_eq!(
        shared.0.lock().unwrap().resolutions.last(),
        Some(&EgressResolution::Queued)
    );
}

fn write_child_request(
    pump: &mut AdapterPump<CodexRuntime, FakeJournal, Mapper>,
    read: &sage_acp_core::NativeRead,
) -> serde_json::Value {
    let mut output = CaptureTransport(Vec::new());
    pump.write_child(&mut output, read).unwrap();
    serde_json::from_slice(&output.0).unwrap()
}

fn import_turns_read(thread: &str) -> sage_acp_core::NativeRead {
    sage_acp_core::NativeRead::ImportTurns {
        thread_id: thread.into(),
        cursor: None,
    }
}

fn importable_sessions_read(excluded: Vec<String>) -> sage_acp_core::NativeRead {
    sage_acp_core::NativeRead::ImportableSessions {
        cursor: None,
        excluded,
    }
}

#[test]
fn import_lists_the_project_cli_sessions_and_reads_only_listed_ones() {
    use sage_acp_core::NativeRpcReply;
    runtime().block_on(async {
        let (mut pump, shared, _) = goal_active_codex_pump();
        let mut output = CaptureTransport(Vec::new());
        assert!(
            pump.write_child(&mut output, &import_turns_read("thread-cli"))
                .is_err()
        );
        let request =
            write_child_request(&mut pump, &importable_sessions_read(vec!["thread-imported".into()]));
        assert_eq!(request["method"], "thread/list");
        assert_eq!(request["params"]["cwd"], r"C:\repo");
        assert_eq!(request["params"]["sourceKinds"], serde_json::json!(["cli"]));
        assert_eq!(request["params"]["archived"], false);
        assert_eq!(request["params"]["useStateDbOnly"], true);
        assert_eq!(
            request["params"]["excludedThreadIds"],
            serde_json::json!(["thread-imported"])
        );
        let reply = codex_line(serde_json::json!({"id":request["id"],"result":{"nextCursor":"next","data":[
            {"id":"thread-cli","name":null,"preview":"  Fix\nthe build ","updatedAt":1700,"ephemeral":false},
            {"id":"thread-sub","preview":"child","updatedAt":1700,"parentThreadId":"thread-cli"}
        ]}}));
        assert!(pump.push_stdout_chunk(&reply, 11).await.unwrap());
        let Some(NativeRpcReply::SessionsPage(page)) = pump.take_native_rpc_reply() else {
            panic!("the listing did not settle");
        };
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
        assert_eq!(
            serde_json::to_value(&page.sessions).unwrap(),
            serde_json::json!([{"threadId":"thread-cli","title":"Fix the build","updatedAt":1700}])
        );
        assert!(
            pump.write_child(&mut output, &import_turns_read("thread-sub"))
                .is_err()
        );
        let request = write_child_request(&mut pump, &import_turns_read("thread-cli"));
        assert_eq!(request["method"], "thread/turns/list");
        assert_eq!(request["params"]["threadId"], "thread-cli");
        assert_eq!(request["params"]["sortDirection"], "desc");
        assert_eq!(request["params"]["limit"], 4);
        let malformed = codex_line(serde_json::json!({"id":request["id"],"result":{
            "data":[{"id":"turn-1","status":"completed","itemsView":"full","items":"bad"}]
        }}));
        assert!(pump.push_stdout_chunk(&malformed, 12).await.unwrap());
        assert_eq!(
            pump.take_native_rpc_reply(),
            Some(NativeRpcReply::Rejected)
        );
        assert!(!pump.adapter.child_read_pending());
        let request = write_child_request(&mut pump, &import_turns_read("thread-cli"));
        let empty = codex_line(
            serde_json::json!({"id":request["id"],"result":{"data":[],"nextCursor":null}}),
        );
        assert!(pump.push_stdout_chunk(&empty, 13).await.unwrap());
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(NativeRpcReply::TurnsPage(_))
        ));
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn an_abandoned_import_read_drops_its_late_answer_and_the_chat_keeps_serving() {
    use sage_acp_core::NativeRpcReply;
    runtime().block_on(async {
        let (mut pump, shared, _) = goal_active_codex_pump();
        let listing = importable_sessions_read(Vec::new());
        let import = import_turns_read("thread-cli");
        let sessions = |id: &serde_json::Value| {
            codex_line(
                serde_json::json!({"id":id,"result":{"nextCursor":null,"data":[
                    {"id":"thread-cli","preview":"Fix the build","updatedAt":1700,"ephemeral":false}
                ]}}),
            )
        };
        let abandoned = write_child_request(&mut pump, &listing);
        pump.abandon_passive_read();
        assert!(!pump.native_rpc_pending());
        assert!(pump.adapter.child_read_pending());
        assert!(
            pump.push_stdout_chunk(&sessions(&abandoned["id"]), 11)
                .await
                .unwrap()
        );
        assert_eq!(pump.take_native_rpc_reply(), None);
        assert!(!pump.adapter.child_read_pending());
        let mut output = CaptureTransport(Vec::new());
        assert!(pump.write_child(&mut output, &import).is_err());

        let oversized = write_child_request(&mut pump, &listing);
        pump.abandon_passive_read();
        assert_eq!(
            pump.adapter
                .accept_oversized_response(&sage_acp_core::EnvelopeId::Num(
                    oversized["id"].as_u64().unwrap()
                )),
            sage_acp_core::OversizedResponseOutcome::Unknown
        );
        assert_eq!(pump.take_native_rpc_reply(), None);

        let request = write_child_request(&mut pump, &listing);
        assert!(
            pump.push_stdout_chunk(&sessions(&request["id"]), 12)
                .await
                .unwrap()
        );
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(NativeRpcReply::SessionsPage(_))
        ));
        let mut output = CaptureTransport(Vec::new());
        pump.write_child(&mut output, &import).unwrap();
        assert!(shared.0.lock().unwrap().durable_batches.is_empty());
    });
}

#[test]
fn a_session_listed_again_stays_importable_past_the_retention_of_new_ones() {
    use sage_acp_core::NativeRpcReply;
    runtime().block_on(async {
        let (mut pump, _, _) = goal_active_codex_pump();
        let mut chunk = 10;
        let page = |prefix: &str, page: usize| -> Vec<String> {
            (0..25)
                .map(|row| format!("{prefix}-{page}-{row}"))
                .collect()
        };
        let mut list = async |pump: &mut AdapterPump<CodexRuntime, FakeJournal, Mapper>,
                              threads: &[String]| {
            let request = write_child_request(pump, &importable_sessions_read(Vec::new()));
            let data: Vec<_> = threads
                .iter()
                .map(|id| serde_json::json!({"id":id,"preview":"Session","updatedAt":1700,"ephemeral":false}))
                .collect();
            let reply = codex_line(
                serde_json::json!({"id":request["id"],"result":{"nextCursor":null,"data":data}}),
            );
            chunk += 1;
            assert!(pump.push_stdout_chunk(&reply, chunk).await.unwrap());
            assert!(matches!(
                pump.take_native_rpc_reply(),
                Some(NativeRpcReply::SessionsPage(_))
            ));
        };
        for index in 0..10 {
            list(&mut pump, &page("old", index)).await;
        }
        let first = page("old", 0);
        list(&mut pump, &first).await;
        for index in 0..9 {
            list(&mut pump, &page("new", index)).await;
        }
        let request = write_child_request(&mut pump, &import_turns_read(&first[0]));
        let empty = codex_line(
            serde_json::json!({"id":request["id"],"result":{"data":[],"nextCursor":null}}),
        );
        chunk += 1;
        assert!(pump.push_stdout_chunk(&empty, chunk).await.unwrap());
        assert!(matches!(
            pump.take_native_rpc_reply(),
            Some(NativeRpcReply::TurnsPage(_))
        ));
        let mut output = CaptureTransport(Vec::new());
        assert!(
            pump.write_child(&mut output, &import_turns_read(&page("old", 1)[0]))
                .is_err()
        );
    });
}

#[test]
fn streaming_50_coalesced_deltas_hashes_once_per_flush_and_enforces_exact_payload_limit() {
    runtime().block_on(async {
        let mut batches = Vec::with_capacity(50);
        let mut text_so_far = String::new();
        for step in 0..50 {
            text_so_far.push_str(&format!("delta-{step:02}-payload-chunk-"));
            batches.push(owned(
                vec![AdapterEvent::Item {
                    id: identity("stream-item"),
                    lifecycle: ItemLifecycle::Streaming,
                    tool_state: None,
                    payload: text(&text_so_far),
                }],
                Vec::new(),
            ));
        }
        let expected_payload = text(&text_so_far);
        let expected_json = serde_json::to_string(&expected_payload).unwrap();
        let expected_digest = sage_acp_store::hex_digest(expected_json.as_bytes());

        let (mut pump, shared) = build_pump(batches);
        super::payload::reset_payload_hash_count();
        for step in 0..50 {
            pump.push_stdout_chunk_deferred(b"{}\n", 1_000 + step)
                .await
                .unwrap();
        }
        assert_eq!(
            super::payload::payload_hash_count(),
            0,
            "coalesced streaming deltas must not SHA-256 hash per token"
        );
        assert!(pump.flush_deferred().await.unwrap());
        let hashes = super::payload::payload_hash_count();
        assert_eq!(
            hashes, 1,
            "flushing 50 coalesced deltas must perform exactly 1 SHA-256 hash"
        );
        {
            let state = shared.0.lock().unwrap();
            assert_eq!(state.durable_batches.len(), 1);
            match state.durable_batches[0].as_slice() {
                [
                    DurableAdapterEvent::Item {
                        payload,
                        payload_digest,
                        ..
                    },
                ] => {
                    assert_eq!(payload, &expected_payload);
                    assert_eq!(payload_digest, &expected_digest);
                }
                other => panic!("unexpected flushed batch: {other:?}"),
            }
        }

        let escaped_oversize = "\"".repeat(140_000);
        let (mut escaped_pump, escaped_shared) = build_pump(vec![owned(
            vec![AdapterEvent::Item {
                id: identity("oversize-escaped"),
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload: text(&escaped_oversize),
            }],
            Vec::new(),
        )]);
        super::payload::reset_payload_hash_count();
        escaped_pump
            .push_stdout_chunk_deferred(b"{}\n", 2_000)
            .await
            .unwrap();
        let _ = escaped_pump.flush_deferred().await.unwrap();
        assert!(!escaped_pump.teardown_required());
        {
            let state = escaped_shared.0.lock().unwrap();
            assert_eq!(state.durable_batches.len(), 1);
            match state.durable_batches[0].as_slice() {
                [
                    DurableAdapterEvent::Item {
                        payload: NormalizedPayload::Text { text },
                        encoded_payload: Some(encoded),
                        ..
                    },
                ] => {
                    assert!(encoded.len() <= LIMITS.wire.normalized_item_bytes as usize);
                    assert!(
                        text.as_str()
                            .contains("truncated to fit 256 KiB item limit")
                    );
                }
                other => panic!("expected degraded escaped item, got: {other:?}"),
            }
        }

        let raw_oversize = "x".repeat(LIMITS.wire.normalized_item_bytes as usize - 10);
        let (mut raw_pump, raw_shared) = build_pump(vec![owned(
            vec![AdapterEvent::Item {
                id: identity("oversize-raw"),
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload: text(&raw_oversize),
            }],
            Vec::new(),
        )]);
        super::payload::reset_payload_hash_count();
        raw_pump
            .push_stdout_chunk_deferred(b"{}\n", 3_000)
            .await
            .unwrap();
        let _ = raw_pump.flush_deferred().await.unwrap();
        assert!(!raw_pump.teardown_required());
        {
            let state = raw_shared.0.lock().unwrap();
            assert_eq!(state.durable_batches.len(), 1);
            match state.durable_batches[0].as_slice() {
                [
                    DurableAdapterEvent::Item {
                        payload: NormalizedPayload::Text { text },
                        encoded_payload: Some(encoded),
                        ..
                    },
                ] => {
                    assert!(encoded.len() <= LIMITS.wire.normalized_item_bytes as usize);
                    assert!(
                        text.as_str()
                            .contains("truncated to fit 256 KiB item limit")
                    );
                }
                other => panic!("expected degraded raw item, got: {other:?}"),
            }
        }
    });
}

#[test]
fn oversized_file_pair_degrades_preceding_file_change_to_summary_only() {
    use sage_acp_protocol::intent::{FileChangeFacts, FileChangeOperation, SafeResourceLocation};

    runtime().block_on(async {
        let oversized_side = "a".repeat(sage_core::limits::DIFF_SIDE_BYTES_MAX + 128);
        let item_id = identity("diff-oversize");
        let diff_payload = NormalizedPayload::file_pending(
            FileChangeFacts {
                resource: SafeResourceLocation::Unavailable {
                    label: SafeText::new("label", "src/huge.rs").unwrap(),
                    display_resource: None,
                    reason:
                        sage_acp_protocol::intent::UnavailableResourceReason::OutsideProjectRoot,
                },
                summary: SafeText::new("summary", "Edited huge file").unwrap(),
                additions: Some(10),
                deletions: Some(5),
                operation: FileChangeOperation::Modify,
            },
            (oversized_side.len() as u64, 16),
            "c".repeat(64),
        );
        let (mut pump, shared) = build_pump(vec![owned(
            vec![
                AdapterEvent::Item {
                    id: item_id.clone(),
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    payload: diff_payload,
                },
                AdapterEvent::FilePair {
                    id: item_id.clone(),
                    external_item_id: item_id.external_id.clone(),
                    old_text: oversized_side,
                    new_text: "replacement text".to_owned(),
                },
            ],
            Vec::new(),
        )]);
        pump.push_stdout_chunk_deferred(b"{}\n", 4_000)
            .await
            .unwrap();
        let _ = pump.flush_deferred().await.unwrap();
        assert!(!pump.teardown_required());
        let state = shared.0.lock().unwrap();
        assert_eq!(state.durable_batches.len(), 1);
        match state.durable_batches[0].as_slice() {
            [
                DurableAdapterEvent::Item {
                    payload:
                        NormalizedPayload::FileChangeDiff {
                            pair_available: false,
                            truncated: true,
                            snapshot_revision: 0,
                            old_bytes: 0,
                            new_bytes: 0,
                            content_digest,
                            ..
                        },
                    ..
                },
            ] => assert!(content_digest.is_empty()),
            other => panic!("expected summary-only downgraded file change, got: {other:?}"),
        }
    });
}

#[test]
fn large_harness_replies_flow_through_active_drain_and_idle_pumps_without_teardown() {
    use sage_acp_core::{EgressToken, HarnessReplyKind};

    let make_reply = |bytes: usize| {
        let mut payload = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":\"".to_vec();
        payload.resize(bytes.saturating_sub(3), b'x');
        payload.extend_from_slice(b"\"}}");
        AdapterEgress::new(
            OutboundFrame::new(payload).expect("reply frame"),
            EgressToken::harness_reply(HarnessReplyKind::FsRead),
        )
    };

    #[derive(Default)]
    struct CaptureTransport(Vec<usize>);

    impl EgressTransport for CaptureTransport {
        fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
            self.0.push(frame.wire_len());
            FrameWriteOutcome::Complete
        }
    }

    runtime().block_on(async {
        // 57 KiB (global.css incident) + 300 KiB (crosses old 256 KiB control batch cap)
        // both arriving in a single multi-frame chunk (active + drain path).
        let (mut pump, _) = pump_with_queue(
            vec![
                owned(Vec::new(), vec![make_reply(57 * 1024)]),
                owned(Vec::new(), vec![make_reply(300 * 1024)]),
                owned(vec![terminal(TurnState::Completed)], Vec::new()),
                // Third reply arrives AFTER turn completion (idle pump path).
                owned(Vec::new(), vec![make_reply(300 * 1024)]),
            ],
            super::egress::queue().unwrap(),
        );
        let mut transport = CaptureTransport::default();
        assert!(pump.push_stdout_chunk(b"{}\n{}\n", 10).await.unwrap());
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Written
        );
        assert!(pump.drain_stdout(11).await.unwrap());
        assert_eq!(
            pump.flush_one(&mut transport).unwrap(),
            FlushDisposition::Written
        );
        assert!(!pump.teardown_required());
        assert_eq!(transport.0.len(), 2);
        assert!(transport.0[0] >= 57 * 1024 - 10);
        assert!(transport.0[1] >= 300 * 1024 - 10);

        // Finish turn and exercise idle pump (CompletedPumpParts) with a 300 KiB HarnessReply.
        assert!(pump.push_stdout_chunk(b"{}\n", 12).await.unwrap());
        let mut completed = pump
            .try_into_completed_parts()
            .unwrap_or_else(|_| panic!("completed parts"));
        completed
            .accept_idle_stdout_chunk(b"{}\n", 13, &mut transport)
            .await
            .expect("idle pump must admit HarnessReply");
        assert_eq!(transport.0.len(), 3);
        assert!(transport.0[2] >= 300 * 1024 - 10);
    });
}

#[test]
fn pr4_reply_lane_downgrade_cancel_priority_oversized_requests_and_delivery_unknown() {
    use sage_acp_core::{EgressToken, HarnessReplyKind};

    let make_reply = |id: u64, bytes: usize| {
        let prefix = format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"content\":\"");
        let mut payload = prefix.into_bytes();
        payload.resize(bytes.saturating_sub(3), b'x');
        payload.extend_from_slice(b"\"}}");
        AdapterEgress::new(
            OutboundFrame::new(payload).expect("reply frame"),
            EgressToken::harness_reply(HarnessReplyKind::FsRead),
        )
    };

    #[derive(Default)]
    struct RecordTransport {
        written: Vec<Vec<u8>>,
        fail_delivery_unknown_next: bool,
    }

    impl EgressTransport for RecordTransport {
        fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
            if self.fail_delivery_unknown_next {
                self.fail_delivery_unknown_next = false;
                return FrameWriteOutcome::DeliveryUnknown { bytes_written: 12 };
            }
            self.written.push(frame.payload().to_vec());
            FrameWriteOutcome::Complete
        }
    }

    runtime().block_on(async {
        // 1. Two oversized JSON-RPC requests in one stream are replied to in exact stream order,
        //    and a dense <= 1 MiB request (depth 40) also gets a bounded -32000 error reply.
        let (mut pump, _) = pump_with_queue(
            vec![owned(vec![terminal(TurnState::Completed)], Vec::new())],
            super::egress::queue().unwrap(),
        );
        let pad = "a".repeat(LIMITS.wire.frame_bytes as usize + 64);
        let stream = format!(
            "{{\"id\":501,\"method\":\"fs/write_text_file\",\"params\":\"{pad}\"}}\n\
             {{\"id\":502,\"method\":\"session/request_permission\",\"params\":\"{pad}\"}}\n\
             {{\"id\":503,\"method\":\"deep/req\",\"params\":{}1{}}}\n\
             {{}}\n",
            "[".repeat(40),
            "]".repeat(40)
        );
        for chunk in stream.as_bytes().chunks(8 * 1024) {
            pump.push_stdout_chunk(chunk, 10).await.unwrap();
            while pump.has_pending_stdout_input() {
                pump.drain_stdout(10).await.unwrap();
            }
        }
        assert!(!pump.teardown_required());
        let mut transport = RecordTransport::default();
        while pump.flush_one(&mut transport).unwrap() == FlushDisposition::Written {}
        let ids: Vec<u64> = transport
            .written
            .iter()
            .map(|raw| {
                let val: serde_json::Value = serde_json::from_slice(raw).unwrap();
                assert_eq!(val["error"]["code"], -32000);
                val["id"].as_u64().unwrap()
            })
            .collect();
        assert_eq!(ids, vec![501, 502, 503]);

        // 2. Reply lane full (two ~1 MiB replies) -> 3rd large reply downgrades cleanly into a
        //    reserved error slot; cancel queued behind them pops FIRST ahead of all replies!
        let max_reply = LIMITS.wire.frame_bytes as usize;
        let (mut lane_pump, _) = pump_with_queue(
            vec![
                owned(Vec::new(), vec![make_reply(601, max_reply)]),
                owned(Vec::new(), vec![make_reply(602, max_reply)]),
                owned(Vec::new(), vec![make_reply(603, max_reply)]),
            ],
            super::egress::queue().unwrap(),
        );
        lane_pump.push_stdout_chunk(b"{}\n", 20).await.unwrap();
        lane_pump.push_stdout_chunk(b"{}\n", 21).await.unwrap();
        lane_pump.push_stdout_chunk(b"{}\n", 22).await.unwrap();
        assert!(!lane_pump.teardown_required());
        cancel_turn_one(&mut lane_pump, "one").unwrap();

        let mut lane_transport = RecordTransport::default();
        assert_eq!(
            lane_pump.flush_one(&mut lane_transport).unwrap(),
            FlushDisposition::Written
        );
        let first: serde_json::Value = serde_json::from_slice(&lane_transport.written[0]).unwrap();
        assert_eq!(first["id"], 1);
        while lane_pump.flush_one(&mut lane_transport).unwrap() == FlushDisposition::Written {}
        assert_eq!(lane_transport.written.len(), 4);
        let first_reply: serde_json::Value =
            serde_json::from_slice(&lane_transport.written[1]).unwrap();
        assert_eq!(first_reply["id"], 601);
        let downgraded: serde_json::Value =
            serde_json::from_slice(&lane_transport.written[3]).unwrap();
        assert_eq!(downgraded["id"], 603);
        assert_eq!(downgraded["error"]["code"], -32000);

        // 3. DeliveryUnknown on the reply lane remains strictly fatal (fail closed).
        let (mut fatal_pump, _) = pump_with_queue(
            vec![owned(Vec::new(), vec![make_reply(701, 64 * 1024)])],
            super::egress::queue().unwrap(),
        );
        fatal_pump.push_stdout_chunk(b"{}\n", 30).await.unwrap();
        let mut failing = RecordTransport {
            written: Vec::new(),
            fail_delivery_unknown_next: true,
        };
        assert_eq!(
            fatal_pump.flush_one(&mut failing).unwrap(),
            FlushDisposition::DeliveryUnknown
        );
        assert!(fatal_pump.teardown_required());
    });
}
