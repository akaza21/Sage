use super::*;
use sage_acp_protocol::{
    lifecycle::{ItemLifecycle, ToolState, TurnState},
    permissions::PermissionDecision,
};
use std::path::PathBuf;

#[test]
fn pi_0742_idless_optional_discovery_error_does_not_break_first_prompt() {
    let mut runtime = fixture_runtime(74);
    ready_until_levels(&mut runtime);
    running(&mut runtime);
    let batch = runtime
        .ingest(
            &frame(json!({
                "type":"response", "command":"get_available_thinking_levels",
                "success":false, "error":"Unknown command: get_available_thinking_levels"
            })),
            &Mapper,
        )
        .expect("optional discovery failure");
    assert!(batch.egress().is_empty());
    assert!(runtime.thinking_request_command.is_none());
    runtime
        .ingest(&frame(json!({"type":"agent_end","messages":[]})), &Mapper)
        .expect("first prompt still completes");
    let batch = runtime
        .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
        .unwrap();
    assert!(batch.events().iter().any(|event| matches!(
        event,
        AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }
    )));
}

#[test]
fn pi_idless_optional_error_rejects_ambiguous_requests_for_the_method() {
    let mut runtime = fixture_runtime(76);
    ready_until_levels(&mut runtime);
    runtime
        .translator
        .begin(Operation::GetThinkingLevels)
        .unwrap();
    assert!(runtime.ingest(&frame(json!({"type":"response","command":"get_available_thinking_levels","success":false})), &Mapper).is_err());
}

#[test]
fn pi_idless_errors_outside_pending_optional_discovery_remain_fatal() {
    for (command, success) in [
        ("get_available_thinking_levels", false),
        ("get_commands", false),
        ("get_state", false),
        ("get_available_thinking_levels", true),
        ("get_commands", true),
    ] {
        let mut runtime = fixture_runtime(75);
        ready(&mut runtime);
        assert!(
            runtime
                .ingest(
                    &frame(json!({"type":"response","command":command,"success":success})),
                    &Mapper
                )
                .is_err()
        );
    }
}

fn thought_update(kind: &str, delta: Option<&str>) -> Value {
    let mut event = json!({"type":kind,"contentIndex":0});
    let partial = json!({"role":"assistant","content":[]});
    event["partial"] = partial.clone();
    if kind == "thinking_end" {
        event["content"] = json!(delta.unwrap_or_default());
    } else if let Some(delta) = delta {
        event["delta"] = json!(delta);
    }
    json!({"type":"message_update","message":partial,"assistantMessageEvent":event})
}

#[test]
fn pi_split_thought_secret_redacts_attached_continuation() {
    let mut runtime = fixture_runtime(63);
    ready(&mut runtime);
    running(&mut runtime);
    let mut rendered = String::new();
    for delta in ["sk-", "private", "-tail", " safe "] {
        let batch = runtime
            .ingest(
                &frame(thought_update("thinking_delta", Some(delta))),
                &Mapper,
            )
            .unwrap();
        rendered.push_str(&format!("{:?}", batch.events()));
    }
    assert!(!rendered.contains("private"));
    assert!(!rendered.contains("-tail"));
    assert!(rendered.contains("[redacted] safe"));
}

#[test]
fn pi_streamed_replies_show_the_home_folder_as_tilde_however_deltas_split_it() {
    let home = std::env::home_dir().expect("home folder");
    let home = home.to_str().expect("UTF-8 home folder");
    let separator = if home.contains('\\') { '\\' } else { '/' };
    let config = format!("{home}{separator}.config");
    let quoted_home = format!("\"{home}");
    let split = home.len() / 2;
    for (kind, deltas, expected) in [
        (
            "text_delta",
            vec![config.as_str()],
            format!("~{separator}.config"),
        ),
        (
            "text_delta",
            vec![&config[..split], &config[split..]],
            format!("~{separator}.config"),
        ),
        (
            "thinking_delta",
            vec![&config[..split], &config[split..]],
            format!("~{separator}.config"),
        ),
        (
            "text_delta",
            vec![home, "2", &format!("{separator}x")],
            format!("{home}2{separator}x"),
        ),
        (
            "text_delta",
            vec![quoted_home.as_str(), " Smith", &format!("{separator}x\"")],
            format!("\"{home} Smith{separator}x\""),
        ),
        (
            "text_delta",
            vec!["/srv/alice:hun", "ter2@db/x done"],
            "[redacted] done".to_owned(),
        ),
    ] {
        let mut runtime = fixture_runtime(64);
        ready(&mut runtime);
        running(&mut runtime);
        runtime
            .ingest(
                &frame(json!({"type":"message_start","message":{"role":"assistant","content":[]}})),
                &Mapper,
            )
            .unwrap();
        let mut shown = String::new();
        for delta in deltas.iter().copied().chain(["\n"]) {
            let batch = runtime
                .ingest(&frame(thought_update(kind, Some(delta))), &Mapper)
                .unwrap();
            for event in batch.events() {
                match event {
                    AdapterEvent::Item {
                        payload: NormalizedPayload::Text { text },
                        ..
                    } => shown = text.as_str().to_owned(),
                    AdapterEvent::Item {
                        payload: NormalizedPayload::ThoughtSummary { summary },
                        ..
                    } => shown = summary.as_str().to_owned(),
                    _ => {}
                }
            }
            assert!(!shown.contains("hun"), "{kind} {deltas:?}: {shown}");
        }
        assert_eq!(shown, format!("{expected}\n"), "{kind} {deltas:?}");
    }
}

#[test]
fn pi_literal_underscore_continuations_preserve_text_and_thought_content() {
    for kind in ["text_delta", "thinking_delta"] {
        let mut runtime = fixture_runtime(69);
        ready(&mut runtime);
        running(&mut runtime);
        runtime
            .ingest(
                &frame(json!({"type":"message_start","message":{"role":"assistant","content":[]}})),
                &Mapper,
            )
            .unwrap();
        runtime
            .ingest(
                &frame(thought_update(kind, Some("Checking snake_"))),
                &Mapper,
            )
            .unwrap();
        let batch = runtime
            .ingest(
                &frame(thought_update(kind, Some("case identifiers"))),
                &Mapper,
            )
            .unwrap();
        assert!(
            matches!(batch.events(), [AdapterEvent::Item {
            payload: NormalizedPayload::Text { text }, ..
        }] if text.as_str() == "Checking snake_case ")
                || matches!(batch.events(), [AdapterEvent::Item {
            payload: NormalizedPayload::ThoughtSummary { summary }, ..
        }] if summary.as_str() == "Checking snake_case ")
        );
    }
}

#[test]
fn pi_retry_continuation_keeps_turn_ownership_until_settlement() {
    assert_continuation(include_str!(
        "../../../../../../testdata/acp/pi/retry_continuation.jsonl"
    ));
}

#[test]
fn pi_compaction_continuation_keeps_turn_ownership_until_settlement() {
    assert_continuation(include_str!(
        "../../../../../../testdata/acp/pi/compaction_continuation.jsonl"
    ));
}

fn assert_continuation(fixture: &str) {
    let mut runtime = fixture_runtime(64);
    ready(&mut runtime);
    running(&mut runtime);
    let mut terminals = 0;
    let mut continued_text = false;
    for line in fixture.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        let settled = value["type"] == "agent_settled";
        let session_notification = value["type"] == "entry_appended";
        let batch = runtime
            .ingest(&frame(value), &Mapper)
            .expect("continuation");
        assert!(
            session_notification
                || !batch
                    .events()
                    .iter()
                    .any(|event| matches!(event, AdapterEvent::IgnoredLate))
        );
        for event in batch.events() {
            if let AdapterEvent::Turn {
                state: TurnState::Completed,
                ..
            } = event
            {
                assert!(settled);
                terminals += 1;
            }
            if let AdapterEvent::Item {
                payload: NormalizedPayload::Text { text },
                ..
            } = event
            {
                continued_text |= text.as_str() == "Recovered";
            }
        }
        if !settled {
            assert!(matches!(
                runtime.command(AdapterCommand::Prompt {
                    prompt: Prompt::new("prompt", "Must not steal ownership").unwrap(),
                    client_message_id: RequiredText::new("client", "next").unwrap(),
                    access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
                }),
                Err(AdapterRuntimeError::Operation)
            ));
        }
    }
    assert!(continued_text);
    assert_eq!(terminals, 1);
}

#[test]
fn pi_compaction_outcomes_use_shared_completed_failed_and_cancelled_lifecycles() {
    let mut runtime = fixture_runtime(65);
    ready(&mut runtime);
    running(&mut runtime);
    let fixture = include_str!("../../../../../../testdata/acp/pi/compaction_outcomes.jsonl");
    let mut lifecycles = Vec::new();
    let mut ids = Vec::new();
    let mut saw_detail_notice = false;
    for line in fixture.lines() {
        let batch = runtime
            .ingest(&frame(serde_json::from_str(line).unwrap()), &Mapper)
            .unwrap();
        let AdapterEvent::Item { id, lifecycle, .. } = &batch.events()[0] else {
            panic!("compaction item expected, got {:?}", batch.events());
        };
        assert!(matches!(
            &batch.events()[0],
            AdapterEvent::Item {
                payload: NormalizedPayload::CompactionNotice,
                ..
            }
        ));
        if *lifecycle == ItemLifecycle::Completed {
            let [
                _,
                AdapterEvent::Session {
                    event:
                        sage_acp_protocol::intent::session_event::SessionScopedEvent::Activity(activity),
                    ..
                },
            ] = batch.events()
            else {
                panic!(
                    "compaction detail activity expected, got {:?}",
                    batch.events()
                );
            };
            assert_eq!(activity.kind.as_str(), "compaction");
            let progress = activity.progress.as_ref().expect("progress").as_str();
            assert!(progress.contains("threshold"), "{progress}");
            assert!(progress.contains("120000"), "{progress}");
            saw_detail_notice = true;
        } else {
            assert_eq!(batch.events().len(), 1, "{:?}", batch.events());
        }
        lifecycles.push(*lifecycle);
        ids.push(id.external_id.clone());
    }
    assert!(saw_detail_notice);
    assert_eq!(
        lifecycles,
        [
            ItemLifecycle::Started,
            ItemLifecycle::Completed,
            ItemLifecycle::Started,
            ItemLifecycle::Cancelled,
            ItemLifecycle::Started,
            ItemLifecycle::Failed
        ]
    );
    assert_eq!(ids[0], ids[1]);
    assert_eq!(ids[2], ids[3]);
    assert_eq!(ids[4], ids[5]);
    assert_ne!(ids[0], ids[2]);
    for kind in ["auto_compaction_start", "auto_compaction_end"] {
        let batch = runtime
            .ingest(&frame(json!({"type":kind})), &Mapper)
            .unwrap();
        assert!(matches!(batch.events(), [AdapterEvent::Unsupported(_)]));
    }
}

#[test]
fn pi_thought_message_end_tool_next_thought_completes_distinct_items() {
    let mut runtime = fixture_runtime(61);
    ready(&mut runtime);
    running(&mut runtime);
    let mut completed = Vec::new();
    for event in [
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        thought_update("thinking_start", None),
        thought_update("thinking_delta", Some("First thought")),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"First thought"}]}}),
        json!({"type":"tool_execution_start","toolCallId":"read-between","toolName":"read","args":{"path":"src/lib.rs"}}),
        json!({"type":"tool_execution_end","toolCallId":"read-between","toolName":"read","result":{"content":[{"type":"text","text":"read"}]},"isError":false}),
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        thought_update("thinking_start", None),
        thought_update("thinking_delta", Some("Second thought")),
        thought_update("thinking_end", Some("Second thought")),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Second thought"}]}}),
    ] {
        let batch = runtime
            .ingest(&frame(event), &Mapper)
            .expect("thought lifecycle");
        for event in batch.events() {
            if let AdapterEvent::Item {
                id,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::ThoughtSummary { summary },
                ..
            } = event
            {
                completed.push((id.external_id.clone(), summary.as_str().to_owned()));
            }
        }
    }
    assert_eq!(completed.len(), 2);
    assert_ne!(completed[0].0, completed[1].0);
    assert_eq!(completed[0].1, "First thought");
    assert_eq!(completed[1].1, "Second thought");
}

#[test]
fn pi_interruption_cancels_the_live_thought_before_the_turn() {
    let mut runtime = fixture_runtime(62);
    ready(&mut runtime);
    running(&mut runtime);
    runtime
        .ingest(
            &frame(thought_update("thinking_delta", Some("Working"))),
            &Mapper,
        )
        .unwrap();
    let cancel = runtime.command(AdapterCommand::Cancel).unwrap();
    deliver(&mut runtime, cancel);
    runtime
        .ingest(
            &frame(json!({"type":"agent_end","messages":[],"willRetry":false})),
            &Mapper,
        )
        .unwrap();
    let batch = runtime
        .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
        .unwrap();
    assert!(matches!(
        batch.events(),
        [
            AdapterEvent::Item {
                lifecycle: ItemLifecycle::Cancelled,
                payload: NormalizedPayload::ThoughtSummary { .. },
                ..
            },
            AdapterEvent::Turn {
                state: TurnState::Cancelled,
                ..
            }
        ]
    ));
}

#[test]
fn pi_aborted_assistant_message_end_cancels_its_thought() {
    let mut runtime = fixture_runtime(68);
    ready(&mut runtime);
    running(&mut runtime);
    runtime
        .ingest(
            &frame(json!({"type":"message_start","message":{"role":"assistant","content":[]}})),
            &Mapper,
        )
        .unwrap();
    runtime
        .ingest(
            &frame(thought_update("thinking_delta", Some("Working"))),
            &Mapper,
        )
        .unwrap();
    let batch = runtime.ingest(&frame(json!({
        "type":"message_end","message":{"role":"assistant","content":[],"stopReason":"aborted"}
    })), &Mapper).unwrap();
    assert!(matches!(
        batch.events(),
        [
            AdapterEvent::Item {
                lifecycle: ItemLifecycle::Cancelled,
                payload: NormalizedPayload::ThoughtSummary { .. },
                ..
            },
            AdapterEvent::Absorbed
        ]
    ));
}

#[test]
fn pi_observed_write_is_declined_and_aborted_without_offering_approval() {
    let mut runtime = fixture_runtime(60);
    ready(&mut runtime);
    running(&mut runtime);
    let batch = runtime
        .ingest(
            &frame(json!({
                "type":"tool_execution_start", "toolCallId":"write-observed", "toolName":"write",
                "args":{"path":r"C:\repo\src\lib.rs", "content":"private"}
            })),
            &Mapper,
        )
        .expect("blocked observation");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::Item {
            lifecycle: ItemLifecycle::Cancelled,
            tool_state: Some(ToolState::Declined),
            payload: NormalizedPayload::ToolCall { .. },
            ..
        }]
    ));
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().is_mandatory());
    assert_eq!(request(&batch.egress()[0])["type"], "abort");
    assert!(matches!(
        runtime.command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("write-observed").unwrap(),
            decision: PermissionDecision::AllowOnce,
        }),
        Err(AdapterRuntimeError::LaterPermissionMiss)
    ));
    let abort = batch.into_parts().1.remove(0);
    runtime.commit_mandatory_egress(abort.token()).unwrap();
    let abort = deliver(&mut runtime, abort);
    runtime
        .ingest(&response(&abort, Value::Null), &Mapper)
        .unwrap();
    runtime
        .ingest(
            &frame(json!({"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"aborted"}]})),
            &Mapper,
        )
        .unwrap();
    let settled = runtime
        .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
        .unwrap();
    assert!(
        settled.events().iter().any(|event| matches!(
            event,
            AdapterEvent::Turn {
                state: TurnState::Interrupted,
                ..
            }
        )),
        "{:?}",
        settled.events()
    );
}

#[test]
fn pi_nonblocking_extension_notifications_never_offer_approval() {
    let mut runtime = fixture_runtime(66);
    ready(&mut runtime);
    running(&mut runtime);
    let batch = runtime.ingest(&frame(json!({"type":"extension_ui_request","id":"notify-1","method":"notify","message":"Working","notifyType":"info"})), &Mapper).unwrap();
    assert!(matches!(batch.events(), [AdapterEvent::Session { .. }]));
    assert!(batch.egress().is_empty());
    let batch = runtime
        .ingest(
            &frame(json!({"type":"permission_request","id":"unproven"})),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(batch.events(), [AdapterEvent::Unsupported(_)]));
    assert!(batch.egress().is_empty());
    let batch = runtime
        .ingest(
            &frame(thought_update("thinking_delta", Some("Still running"))),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        batch.events(),
        [AdapterEvent::Item {
            payload: NormalizedPayload::ThoughtSummary { .. },
            ..
        }]
    ));
}

#[test]
fn pi_blocking_extension_confirm_allows_once_with_a_real_dialog_response() {
    let mut runtime = fixture_runtime(67);
    ready(&mut runtime);
    running(&mut runtime);
    let batch = runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request","id":"gate-confirm","method":"confirm",
                "title":"Allow tool?","message":"Allow write?"
            })),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        batch.events(),
        [AdapterEvent::PermissionRequest { .. }]
    ));
    let reply = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("gate-confirm").unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .unwrap();
    assert_eq!(
        request(&reply),
        json!({
            "type":"extension_ui_response","id":"gate-confirm","confirmed":true
        })
    );
    assert!(!reply.token().is_mandatory());
}

struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("sage-pi-reg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        Self { root }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn bridged_runtime(epoch: u64) -> (PiRuntime, TempWorkspace) {
    let workspace = TempWorkspace::new();
    let mut runtime = fixture_runtime(epoch);
    runtime.enable_bridge(
        sage_workspace::Workspace::open("project", "root-pi", &workspace.root).unwrap(),
    );
    runtime
        .ingest(&frame(super::bridge_ready::announcement()), &Mapper)
        .unwrap();
    ready(&mut runtime);
    let egress = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "work").unwrap(),
            client_message_id: RequiredText::new("client", format!("reg-{epoch}")).unwrap(),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite,
        })
        .unwrap();
    let sent = deliver(&mut runtime, egress);
    runtime
        .ingest(&response(&sent, Value::Null), &Mapper)
        .unwrap();
    runtime
        .ingest(&frame(json!({"type":"agent_start"})), &Mapper)
        .unwrap();
    (runtime, workspace)
}

#[test]
fn pi_unrelated_command_errors_never_poison_during_dialog_or_after_bridge_denial() {
    let (mut runtime, _ws) = bridged_runtime(68);

    // 1. Open a native confirm permission dialog (denyIntent has empty command_id).
    runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request","id":"confirm-open","method":"confirm",
                "title":"Allow?","message":"Allow step?"
            })),
            &Mapper,
        )
        .unwrap();
    // Unrelated RPC failure while confirm is open must return Error, not poison.
    let models_egress = runtime
        .command(AdapterCommand::ModelPage { cursor: None })
        .unwrap();
    let models_req = deliver(&mut runtime, models_egress);
    let models_err = runtime
        .ingest(
            &frame(json!({
                "type":"response","id":models_req["id"],"command":"get_available_models",
                "success":false,"error":"catalog busy"
            })),
            &Mapper,
        )
        .expect("unrelated model failure must not poison open permission");
    assert!(matches!(models_err.events(), [AdapterEvent::Error(_)]));

    // Approve the open confirm so we can exercise a bridge denial cleanly.
    let confirm_allow = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("confirm-open").unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .unwrap();
    let _ = deliver(&mut runtime, confirm_allow);

    // 2. Ask and decline a bridge shell command.
    runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"sh-deny","toolName":"bash","args":{"command":"echo hi"}})),
            &Mapper,
        )
        .unwrap();
    let prepare = runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request","id":"prep-deny","method":"input",
                "title":"sage.pi.prepare.v1","placeholder":json!({
                    "version":1,"tool":"bash","toolCallId":"sh-deny","args":{"command":"echo hi"}
                }).to_string()
            })),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        prepare.events(),
        [AdapterEvent::PermissionRequest { .. }]
    ));
    let deny_egress = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("prep-deny").unwrap(),
            decision: PermissionDecision::Deny(None),
        })
        .unwrap();
    runtime
        .commit_mandatory_egress(deny_egress.token())
        .unwrap();
    let _ = deliver(&mut runtime, deny_egress);

    // A later command failure (even get_available_models) must not poison after bridge decline.
    let later_egress = runtime
        .command(AdapterCommand::ModelPage { cursor: None })
        .unwrap();
    let later_models = deliver(&mut runtime, later_egress);
    let later_err = runtime
        .ingest(
            &frame(json!({
                "type":"response","id":later_models["id"],"command":"get_available_models",
                "success":false,"error":"transient refresh error"
            })),
            &Mapper,
        )
        .expect("later unrelated failure after bridge denial must not poison");
    assert!(matches!(later_err.events(), [AdapterEvent::Error(_)]));

    // Bridge remains healthy for another read/extension operation in the same turn.
    let followup = runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"grep-after","toolName":"grep","args":{"pattern":"fn","path":"Cargo.toml"}})),
            &Mapper,
        )
        .expect("runtime must remain unpoisoned");
    assert!(matches!(followup.events(), [AdapterEvent::Item { .. }]));

    // Genuine failed mandatory abort must still poison the session.
    let mut unbridged = fixture_runtime(680);
    ready(&mut unbridged);
    running(&mut unbridged);
    let blocked = unbridged
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"bad-write","toolName":"write","args":{"path":"x.txt"}})),
            &Mapper,
        )
        .unwrap();
    let abort = blocked.into_parts().1.remove(0);
    unbridged.commit_mandatory_egress(abort.token()).unwrap();
    let abort = deliver(&mut unbridged, abort);
    let poisoned = unbridged.ingest(
        &frame(json!({"type":"response","id":abort["id"],"command":"abort","success":false,"error":"abort refused"})),
        &Mapper,
    );
    assert!(matches!(
        poisoned,
        Err(AdapterRuntimeError::MandatoryDenyTeardown)
    ));
}

#[test]
fn pi_read_only_search_builtins_and_mcp_tools_project_shared_categories() {
    struct RootMapper {
        root: PathBuf,
        canonical_root: PathBuf,
    }
    impl crate::acp::bindings::adapter::ResourceMapper for RootMapper {
        fn map_existing(
            &self,
            path: &str,
        ) -> Result<
            sage_acp_protocol::intent::SafeResourceRef,
            sage_acp_protocol::intent::UnavailableResourceReason,
        > {
            let candidate = PathBuf::from(path);
            let rel = candidate
                .strip_prefix(&self.root)
                .or_else(|_| candidate.strip_prefix(&self.canonical_root))
                .map_err(|_| sage_acp_protocol::intent::UnavailableResourceReason::Foreign)?
                .to_string_lossy()
                .replace('\\', "/");
            SafeResourceRef::new(SageRootId::parse("root-pi").unwrap(), rel)
                .map_err(|_| sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
        }
    }

    let (mut runtime, ws) = bridged_runtime(69);
    let mapper = RootMapper {
        root: ws.root.clone(),
        canonical_root: std::fs::canonicalize(&ws.root).unwrap(),
    };

    for (id, name, args, expected_label) in [
        (
            "s-grep",
            "grep",
            json!({"pattern":"alpha","path":"Cargo.toml"}),
            "Searched Cargo.toml",
        ),
        (
            "s-find",
            "find",
            json!({"pattern":"*.rs","path":"src-tauri"}),
            "Searched src-tauri",
        ),
        (
            "s-ls",
            "ls",
            json!({"path":"src-tauri"}),
            "Listed src-tauri",
        ),
    ] {
        let batch = runtime
            .ingest(
                &frame(json!({"type":"tool_execution_start","toolCallId":id,"toolName":name,"args":args})),
                &mapper,
            )
            .unwrap();
        let [
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        label,
                        locations,
                        ..
                    },
                ..
            },
        ] = batch.events()
        else {
            panic!("expected tool item for {name}, got {:?}", batch.events());
        };
        assert_eq!(*category, ToolCategory::Search);
        assert_eq!(label.as_str(), expected_label);
        assert!(!locations.is_empty(), "expected location for {name}");
    }

    // MCP call starts as Mcp with server metadata and preserves both across bridge approval.
    let mcp_start = runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"mcp-1","toolName":"mcp__github__list_prs","args":{}})),
            &mapper,
        )
        .unwrap();
    let [
        AdapterEvent::Item {
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    label,
                    execution,
                    ..
                },
            ..
        },
    ] = mcp_start.events()
    else {
        panic!("expected MCP tool item, got {:?}", mcp_start.events());
    };
    assert_eq!(*category, ToolCategory::Mcp);
    assert_eq!(label.as_str(), "list_prs");
    assert_eq!(
        execution.mcp_server.as_ref().map(|s| s.as_str()),
        Some("github")
    );

    let mcp_prep = runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request","id":"prep-mcp","method":"input",
                "title":"sage.pi.prepare.v1","placeholder":json!({
                    "version":1,"tool":"mcp__github__list_prs","kind":"extension",
                    "toolCallId":"mcp-1","label":"MCP: mcp__github__list_prs","args":{}
                }).to_string()
            })),
            &mapper,
        )
        .unwrap();
    let [
        AdapterEvent::Item {
            payload:
                NormalizedPayload::ToolCall {
                    category: prep_category,
                    label: prep_label,
                    execution: prep_exec,
                    ..
                },
            ..
        },
        AdapterEvent::PermissionRequest {
            payload:
                NormalizedPayload::PermissionRequest {
                    category: perm_category,
                    ..
                },
            ..
        },
    ] = mcp_prep.events()
    else {
        panic!(
            "expected MCP update and permission request, got {:?}",
            mcp_prep.events()
        );
    };
    assert_eq!(*prep_category, ToolCategory::Mcp);
    assert_eq!(prep_label.as_str(), "list_prs");
    assert_eq!(
        prep_exec.mcp_server.as_ref().map(|s| s.as_str()),
        Some("github")
    );
    assert_eq!(*perm_category, ToolCategory::Mcp);
}

#[test]
fn pi_compaction_end_surfaces_reason_and_estimated_tokens_after() {
    let mut runtime = fixture_runtime(70);
    ready(&mut runtime);
    running(&mut runtime);
    runtime
        .ingest(
            &frame(json!({"type":"compaction_start","reason":"overflow"})),
            &Mapper,
        )
        .unwrap();
    let ended = runtime
        .ingest(
            &frame(json!({
                "type":"compaction_end",
                "reason":"overflow",
                "aborted":false,
                "willRetry":false,
                "result":{"summary":"S","tokensBefore":120000,"estimatedTokensAfter":38000}
            })),
            &Mapper,
        )
        .unwrap();
    let [
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::CompactionNotice,
            ..
        },
        AdapterEvent::Session {
            event: sage_acp_protocol::intent::session_event::SessionScopedEvent::Activity(activity),
            ..
        },
    ] = ended.events()
    else {
        panic!(
            "expected compaction item + activity, got {:?}",
            ended.events()
        );
    };
    let progress = activity.progress.as_ref().expect("progress").as_str();
    assert!(progress.contains("overflow"), "{progress}");
    assert!(progress.contains("120000"), "{progress}");
    assert!(progress.contains("38000"), "{progress}");
}
