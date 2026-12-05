use std::sync::Arc;

use serde_json::{Value, json};

use super::{FILE, Fact, Mapper, NEW_TEXT, OLD_TEXT, STEER, STEER_CLIENT_ID, Scenario, frame};
use crate::{
    acp::{
        bindings::{
            adapter::{AdapterCommand, AdapterEgress, EgressResolution, HarnessAdapter},
            runtime::RuntimeFactory,
            standard_acp::{
                AntigravityBindingRegistration, StandardAcpBindingSource,
                StandardAcpRuntimeFactory,
                custom_executable::write_test_executable,
                profile_for,
                translator::{AdapterEvent, StandardAcpTranslator},
            },
        },
        transcript_quote::Prompt,
    },
    project_registry::ProjectRootAuthority,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SageAgentSessionId, SageProjectId,
        SageRootId,
    },
};

const SESSION: &str = "acp-session-1";

pub(super) fn claude(scenario: Scenario) -> Option<Vec<Fact>> {
    steerable(scenario).then(|| run("claude-code", scenario))
}

/// ACP has no way to add a message to a running prompt; the binding refuses
/// a steer, so the composer waits for the turn to end.
fn steerable(scenario: Scenario) -> bool {
    scenario != Scenario::SteeredMessage
}

pub(super) fn generic(scenario: Scenario) -> Option<Vec<Fact>> {
    steerable(scenario).then(|| run("gemini-cli", scenario))
}

pub(super) fn antigravity(scenario: Scenario) -> Option<Vec<Fact>> {
    steerable(scenario).then(|| run_antigravity_runtime(scenario))
}

fn update(update: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION,"update":update}})
}

fn text(kind: &str, id: &str, text: &str) -> Value {
    update(json!({"sessionUpdate":kind,"messageId":id,"content":{"type":"text","text":text}}))
}

fn read_call(status: &str) -> Value {
    read_call_at(status, FILE)
}

fn read_call_at(status: &str, file: &str) -> Value {
    update(json!({
        "sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read src/lib.rs",
        "kind":"read","status":status,"locations":[{"path":file}],"rawInput":{"file_path":file}
    }))
}

fn settle(status: &str, output: &str) -> Value {
    update(json!({
        "sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":status,
        "content":[{"type":"content","content":{"type":"text","text":output}}]
    }))
}

fn frames(scenario: Scenario) -> (Vec<Value>, &'static str) {
    let frames = match scenario {
        Scenario::ThinkingThenLinkedText => vec![
            text("agent_thought_chunk", "thought-1", "Checking the guide."),
            text(
                "agent_message_chunk",
                "message-1",
                "See [the guide](https://example.com/guide).",
            ),
        ],
        Scenario::ToolCompletes => vec![read_call("pending"), settle("completed", OLD_TEXT)],
        Scenario::ToolFailsMidTurn => vec![
            read_call("pending"),
            settle("failed", "Permission denied"),
            text("agent_message_chunk", "message-1", "The read failed."),
        ],
        Scenario::CommandWithOutput => vec![
            update(json!({
                "sessionUpdate":"tool_call","toolCallId":"tool-1","title":"echo hello",
                "kind":"execute","status":"in_progress","rawInput":{"command":"echo hello"}
            })),
            // The exit status in the ACP `TerminalExitStatus` spelling.
            update(json!({
                "sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed",
                "content":[{"type":"content","content":{"type":"text","text":"hello"}}],
                "rawOutput":{"exitCode":0}
            })),
        ],
        Scenario::FileEditWithDiff => vec![
            update(json!({
                "sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Edit src/lib.rs",
                "kind":"edit","status":"pending","locations":[{"path":FILE}],
                "rawInput":{"file_path":FILE,"old_string":"41","new_string":"42"}
            })),
            update(json!({
                "sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed",
                "content":[{"type":"diff","path":FILE,"oldText":OLD_TEXT,"newText":NEW_TEXT}]
            })),
        ],
        Scenario::PlanUpdate => vec![
            update(json!({"sessionUpdate":"plan","entries":[
                {"content":"Inspect","priority":"high","status":"in_progress"},
                {"content":"Edit","priority":"high","status":"pending"}
            ]})),
            update(json!({"sessionUpdate":"plan","entries":[
                {"content":"Inspect","priority":"high","status":"completed"},
                {"content":"Edit","priority":"high","status":"in_progress"},
                {"content":"Test","priority":"medium","status":"pending"}
            ]})),
        ],
        Scenario::CancelledWithRunningTool => vec![read_call("in_progress")],
        Scenario::SteeredMessage => unreachable!("ACP cannot steer"),
    };
    let stop = match scenario {
        Scenario::CancelledWithRunningTool => "cancelled",
        _ => "end_turn",
    };
    (frames, stop)
}

fn run(profile: &str, scenario: Scenario) -> Vec<Fact> {
    let mut translator =
        StandardAcpTranslator::new(profile_for(profile).expect("profile"), SESSION).unwrap();
    translator.begin_prompt("3").unwrap();
    let (frames, stop) = frames(scenario);
    let mut facts = Vec::new();
    for frame in frames {
        facts.extend(
            translator
                .translate_notification_value(frame.clone(), &Mapper::repo())
                .unwrap_or_else(|error| panic!("{profile} refused {frame}: {error:?}"))
                .into_iter()
                .filter_map(fact),
        );
    }
    if scenario == Scenario::CancelledWithRunningTool {
        // A user stop: Sage records the cancel intent and the runtime writes
        // the `session/cancel` notification, which has no reply and never
        // reaches the translator. The agent answers by settling the pending
        // `session/prompt` with stopReason `cancelled`.
        facts.push(Fact::UserCancel);
    }
    facts.extend(
        translator
            .translate_prompt_result_value(
                json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":stop}}),
            )
            .expect("prompt result")
            .into_iter()
            .filter_map(fact),
    );
    facts
}

fn run_antigravity_runtime(scenario: Scenario) -> Vec<Fact> {
    let root = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-parity-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).expect("parity src dir");
    std::fs::write(root.join("src/lib.rs"), OLD_TEXT).expect("parity lib.rs");
    let root = root.canonicalize().expect("canonical root");
    let root_simple = sage_core::win32_path::simplified(&root);
    let root_str = root_simple.to_string_lossy().into_owned();
    let file_str = root_simple
        .join("src")
        .join("lib.rs")
        .to_string_lossy()
        .into_owned();
    let mapper = Mapper(root_str.clone());

    let exe_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let exe = root.join(exe_name);
    write_test_executable(&exe, b"synthetic-agy-parity");
    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &exe, "1.5.19",
    ));
    let binding = registration.admitted().expect("admitted");
    let source: Arc<dyn StandardAcpBindingSource> = registration.clone();
    let project_root = ProjectRootAuthority::for_test(
        SageProjectId::parse("project-agy-parity").unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-1").unwrap(),
        &root,
    )
    .expect("project root");
    let mut runtime = Box::new(StandardAcpRuntimeFactory::from_admitted_binding(
        source,
        binding,
        project_root,
    ))
    .construct(
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-agy-parity").unwrap(),
    )
    .expect("construct");

    let deliver = |rt: &mut crate::acp::bindings::runtime::NativeRuntime, egress: AdapterEgress| {
        let req: Value = serde_json::from_slice(egress.frame().payload()).expect("wire");
        rt.resolve_egress(egress.into_token(), EgressResolution::Written)
            .expect("written");
        req
    };

    let init = runtime.command(AdapterCommand::Initialize).expect("init");
    deliver(&mut runtime, init);
    runtime
        .ingest(
            &frame(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "embeddedContext": true, "image": true },
                        "sessionCapabilities": { "load": {}, "resume": {}, "list": {}, "close": {} }
                    }
                }
            })),
            &mapper,
        )
        .expect("init reply");

    let open = runtime
        .command(AdapterCommand::NewSession {
            native_root: root_str.clone(),
            model: None,
        })
        .expect("new session");
    deliver(&mut runtime, open);
    runtime
        .ingest(
            &frame(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": SESSION,
                    "modes": {
                        "currentModeId": "auto",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept Edits" },
                            { "id": "auto", "name": "Auto" },
                            { "id": "plan", "name": "Plan" }
                        ]
                    }
                }
            })),
            &mapper,
        )
        .expect("session ready");

    let prompt = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Render parity").unwrap(),
            client_message_id: RequiredText::new("client", "client-1").unwrap(),
            access_mode: SessionAccessMode::Auto,
        })
        .expect("prompt");
    deliver(&mut runtime, prompt);

    let mut facts = Vec::new();
    let ingest = |rt: &mut crate::acp::bindings::runtime::NativeRuntime,
                  facts: &mut Vec<Fact>,
                  value: Value| {
        let batch = rt
            .ingest(&frame(&value), &mapper)
            .unwrap_or_else(|error| panic!("antigravity refused {value}: {error:?}"));
        facts.extend(
            batch
                .events()
                .iter()
                .cloned()
                .filter_map(super::adapter_fact),
        );
    };

    let agy_frames: Vec<Value> = match scenario {
        Scenario::ToolCompletes => vec![
            read_call_at("pending", &file_str),
            settle("completed", OLD_TEXT),
        ],
        Scenario::ToolFailsMidTurn => vec![
            read_call_at("pending", &file_str),
            settle("failed", "Permission denied"),
            text("agent_message_chunk", "message-1", "The read failed."),
        ],
        Scenario::FileEditWithDiff => vec![
            update(json!({
                "sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Edit src/lib.rs",
                "kind":"edit","status":"pending","locations":[{"path":file_str}],
                "rawInput":{"file_path":file_str,"old_string":"41","new_string":"42"}
            })),
            update(json!({
                "sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed",
                "content":[{"type":"diff","path":file_str,"oldText":OLD_TEXT,"newText":NEW_TEXT}]
            })),
        ],
        Scenario::CancelledWithRunningTool => vec![read_call_at("in_progress", &file_str)],
        Scenario::SteeredMessage => vec![text(
            "agent_message_chunk",
            "message-1",
            "Starting on lib.rs.",
        )],
        other => frames(other).0,
    };

    for value in agy_frames {
        ingest(&mut runtime, &mut facts, value);
    }

    if scenario == Scenario::SteeredMessage {
        let steer = runtime
            .command(AdapterCommand::Steer {
                prompt: Prompt::new("prompt", STEER).unwrap(),
                client_message_id: RequiredText::new("client", STEER_CLIENT_ID).unwrap(),
            })
            .expect("steer");
        let steer_wire = deliver(&mut runtime, steer);
        assert_eq!(steer_wire["method"], "session/prompt");
        ingest(
            &mut runtime,
            &mut facts,
            json!({"jsonrpc":"2.0","id":steer_wire["id"],"result":{"stopReason":"end_turn"}}),
        );
        ingest(
            &mut runtime,
            &mut facts,
            update(
                json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":STEER}}),
            ),
        );
        ingest(
            &mut runtime,
            &mut facts,
            text("agent_message_chunk", "message-2", "Switching to main.rs."),
        );
    }

    if scenario == Scenario::CancelledWithRunningTool {
        let cancel = runtime.command(AdapterCommand::Cancel).expect("cancel");
        let cancel_wire = deliver(&mut runtime, cancel);
        assert_eq!(cancel_wire["method"], "session/cancel");
        facts.push(Fact::UserCancel);
    }

    let stop = match scenario {
        Scenario::CancelledWithRunningTool => "cancelled",
        _ => "end_turn",
    };
    ingest(
        &mut runtime,
        &mut facts,
        json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":stop}}),
    );
    let _ = std::fs::remove_dir_all(&root);
    facts
}

fn fact(event: AdapterEvent) -> Option<Fact> {
    Some(match event {
        AdapterEvent::Item {
            external_key,
            lifecycle,
            tool_state,
            payload,
        } => Fact::Item {
            key: external_key.as_str().to_owned(),
            lifecycle,
            tool_state,
            payload,
        },
        AdapterEvent::FilePair {
            external_key,
            old_text,
            new_text,
        } => Fact::Pair {
            key: external_key.as_str().to_owned(),
            old_text,
            new_text,
        },
        AdapterEvent::TurnTerminal(terminal) => Fact::Turn(terminal.turn_state()),
        _ => return None,
    })
}
