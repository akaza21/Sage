//! Milestone 2 (`AGY-04`, `AGY-05`, `AGY-06`) behavioral tests covering:
//! - `session/load`, `session/resume`, and `session/list` client-side normalized `cwd` filtering
//! - Dynamic `configOptions` & `modes` (`NewSession { model: Some(_) }`, ordered `model` ->
//!   `thought_level`, dynamic morphing/removal, `"Default"` sentinel, lazy hydration,
//!   `NativeRuntime::publish_config()`, honest mode-governed access enforcement)
//! - Protocol-wide `elicitation/create` (`MAX_ELICITATIONS = 8`) and bounded `fs/read_text_file`

use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};

use crate::{
    acp::{
        bindings::{
            adapter::{AdapterCommand, AdapterEvent, AdapterRuntimeError, HarnessAdapter},
            runtime::{NativeRuntime, RuntimeFactory},
            standard_acp::{
                AntigravityBindingRegistration, StandardAcpRuntimeFactory,
                custom_executable::write_test_executable,
            },
        },
        goal::{NativeRead, NativeRpcReply},
        session_config::ConfigChannel,
        transcript_quote::Prompt,
    },
    project_registry::ProjectRootAuthority,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId,
        SageProjectId, SageRootId,
    },
    intent::{ExternalId, ModelId, NormalizedPayload, session_event::SessionScopedEvent},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigValue},
};

use super::{Mapper, SESSION, frame, wire, written};

struct AntigravityFixture {
    root: PathBuf,
    runtime: NativeRuntime,
    owner: RuntimeOwner,
    channel: Arc<ConfigChannel>,
}

impl Drop for AntigravityFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn antigravity_runtime(label: &str) -> AntigravityFixture {
    let root = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-m2-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let exe_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let executable = root.join(exe_name);
    write_test_executable(&executable, b"synthetic-agy-m2");

    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &executable,
        "1.5.19",
    ));
    let binding = registration.admitted().expect("admitted");
    let project_id = SageProjectId::parse(format!("project-agy-{label}")).unwrap();
    let chat_id = SageChatId::parse(format!("chat-agy-{label}")).unwrap();
    let session_id = SageAgentSessionId::parse(format!("session-agy-{label}")).unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let project_root = ProjectRootAuthority::for_test(
        project_id.clone(),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-agy-{label}")).unwrap(),
        &root,
    )
    .expect("project root");
    let mut runtime = Box::new(StandardAcpRuntimeFactory::from_admitted_binding(
        registration,
        binding,
        project_root,
    ))
    .construct(epoch, session_id.clone())
    .expect("construct");
    let owner = RuntimeOwner {
        project_id,
        chat_id,
        session_id,
        runtime_epoch: epoch,
    };
    let channel = Arc::new(ConfigChannel::default());
    channel.reserve(owner.clone());
    channel.publish(&owner);
    runtime.attach_config(owner.clone(), Arc::clone(&channel));
    AntigravityFixture {
        root,
        runtime,
        owner,
        channel,
    }
}

fn init_agy(runtime: &mut NativeRuntime) {
    let egress = runtime.command(AdapterCommand::Initialize).expect("init");
    let sent = written(runtime, egress);
    assert_eq!(
        sent["params"]["clientCapabilities"]["fs"]["readTextFile"],
        true
    );
    assert_eq!(
        sent["params"]["clientCapabilities"]["fs"]["writeTextFile"],
        false
    );
    assert!(sent["params"]["clientCapabilities"]["elicitation"].is_object());
    let batch = runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "embeddedContext": true, "image": true },
                        "sessionCapabilities": {
                            "load": {},
                            "resume": {},
                            "list": {},
                            "close": {},
                            "additionalDirectories": {}
                        }
                    }
                }
            })),
            &Mapper,
        )
        .expect("init reply");
    let AdapterEvent::Initialized { capabilities } = &batch.into_parts().0[0] else {
        panic!("expected Initialized");
    };
    assert!(capabilities.load_session);
    assert!(capabilities.resume_session);
    assert!(capabilities.native_session_import);
    assert!(capabilities.prompt_images);
    assert!(capabilities.prompt_resources);
}

fn agy_modes_and_config(model: &str, efforts: &[&str]) -> Value {
    let mut config_options = vec![
        json!({
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": "default",
            "options": [
                {"value": "default", "name": "Ask"},
                {"value": "accept-edits", "name": "Accept Edits"},
                {"value": "plan", "name": "Plan"},
                {"value": "auto", "name": "Auto"}
            ]
        }),
        json!({
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": model,
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"},
                {"value": "gemini-pro-orchestrator", "name": "Orchestrator"}
            ]
        }),
    ];
    if !efforts.is_empty() {
        let opts: Vec<Value> = efforts
            .iter()
            .map(|e| json!({"value": e, "name": e}))
            .collect();
        config_options.push(json!({
            "id": "thought_level",
            "name": "Effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": efforts[0],
            "options": opts
        }));
    }
    json!({
        "modes": {
            "currentModeId": "default",
            "availableModes": [
                {"id": "default", "name": "Ask"},
                {"id": "accept-edits", "name": "Accept Edits"},
                {"id": "plan", "name": "Plan"},
                {"id": "auto", "name": "Auto"}
            ]
        },
        "configOptions": config_options
    })
}

fn open_agy_session(fix: &mut AntigravityFixture) {
    init_agy(&mut fix.runtime);
    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    written(&mut fix.runtime, open);
    let mut result = agy_modes_and_config("gemini-4-neon", &["high", "medium", "low", "xhigh"]);
    result["sessionId"] = json!(SESSION);
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "result": result})),
            &Mapper,
        )
        .expect("session open");
    assert!(
        batch
            .into_parts()
            .0
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
}

#[test]
fn load_resume_and_session_list_filter_mixed_windows_cwds_and_cap_200() {
    let mut fix = antigravity_runtime("session-ops");
    init_agy(&mut fix.runtime);

    // LoadSession uses workspace_root (AdapterCommand::LoadSession carries no native_root)
    // and absorbs replay session/update notifications while pending.
    let load = fix
        .runtime
        .command(AdapterCommand::LoadSession {
            external_session_id: ExternalId::new("externalSessionId", SESSION).unwrap(),
        })
        .expect("load session");
    let sent = written(&mut fix.runtime, load);
    assert_eq!(sent["method"], "session/load");
    assert_eq!(sent["params"]["sessionId"], SESSION);
    assert!(!sent["params"]["cwd"].as_str().unwrap_or("").is_empty());

    let replay = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "replayed history"}
                    }
                }
            })),
            &Mapper,
        )
        .expect("absorb replay");
    assert_eq!(replay.into_parts().0, vec![AdapterEvent::Absorbed]);

    let result = agy_modes_and_config("gemini-4-neon", &["high", "low"]);
    let ready = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "result": result})),
            &Mapper,
        )
        .expect("load reply");
    assert!(
        ready
            .into_parts()
            .0
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: true, .. }))
    );

    // NativeRead::ImportableSessions filters client-side against workspace_root,
    // accepting both native and percent-encoded Windows drive forms and dropping
    // unrelated workspaces + excluded sessions, capped at 200.
    let read_egress = fix
        .runtime
        .native_read(&NativeRead::ImportableSessions {
            cursor: None,
            excluded: vec!["already-imported".into()],
        })
        .expect("native read");
    let read_sent = written(&mut fix.runtime, read_egress);
    assert_eq!(read_sent["method"], "session/list");
    let list_id = read_sent["id"].as_u64().unwrap();

    let clean_root = sage_core::win32_path::simplified(&fix.root);
    let native_cwd = clean_root.to_string_lossy().into_owned();
    let alt_cwd = if cfg!(windows) && native_cwd.len() >= 3 {
        let drive = native_cwd.chars().next().unwrap().to_ascii_lowercase();
        let tail = native_cwd[2..].replace('\\', "/");
        format!("/{drive}%3A{tail}")
    } else {
        format!("file://{native_cwd}")
    };

    let mut sessions = vec![
        json!({"sessionId": "match-native", "cwd": native_cwd, "title": "Native Path", "updatedAt": "2026-12-02T12:00:00Z"}),
        json!({"sessionId": "match-encoded", "cwd": alt_cwd, "title": "Encoded Path", "updatedAt": 1_700_000_000}),
        json!({"sessionId": "already-imported", "cwd": native_cwd, "title": "Skip Me"}),
        json!({"sessionId": "other-workspace", "cwd": r"C:\totally-different-workspace", "title": "Leak"}),
    ];
    for i in 0..220 {
        sessions.push(json!({
            "sessionId": format!("extra-{i}"),
            "cwd": native_cwd,
            "title": format!("Extra {i}")
        }));
    }
    let _ = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": list_id,
                "result": { "sessions": sessions, "nextCursor": "page-2" }
            })),
            &Mapper,
        )
        .expect("list reply");
    let Some(NativeRpcReply::SessionsPage(page)) = fix.runtime.take_native_rpc_reply() else {
        panic!("expected SessionsPage");
    };
    assert_eq!(page.sessions.len(), 200);
    assert_eq!(page.sessions[0].thread_id, "match-native");
    assert_eq!(page.sessions[1].thread_id, "match-encoded");
    assert!(
        page.sessions
            .iter()
            .all(|s| s.thread_id != "other-workspace")
    );
    assert!(
        page.sessions
            .iter()
            .all(|s| s.thread_id != "already-imported")
    );
    assert_eq!(page.next_cursor.as_deref(), Some("page-2"));
}

#[test]
fn initial_model_and_dynamic_config_morphing_clear_removed_thought_level_and_strip_default() {
    let mut fix = antigravity_runtime("config-morph");
    init_agy(&mut fix.runtime);

    // NewSession with explicit model triggers session/set_config_option for `model` first.
    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: Some(ModelId::new("modelId", "gemini-4-carbon").unwrap()),
        })
        .expect("new session with model");
    written(&mut fix.runtime, open);
    let mut open_result =
        agy_modes_and_config("gemini-4-neon", &["high", "medium", "low", "xhigh"]);
    open_result["sessionId"] = json!(SESSION);
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "result": open_result})),
            &Mapper,
        )
        .expect("new session response");
    let (events, mut egresses) = batch.into_parts();
    assert!(
        events.is_empty(),
        "SessionReady waits for initial model mutation"
    );
    assert_eq!(egresses.len(), 1);
    let set_model = written(&mut fix.runtime, egresses.pop().unwrap());
    assert_eq!(set_model["method"], "session/set_config_option");
    assert_eq!(set_model["params"]["configId"], "model");
    assert_eq!(set_model["params"]["value"], "gemini-4-carbon");

    // Agent responds with shrunk thought_level choices `[low, medium, high]`.
    let shrunk = agy_modes_and_config("gemini-4-carbon", &["high", "medium", "low"]);
    let ready_batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": set_model["id"], "result": shrunk})),
            &Mapper,
        )
        .expect("model response");
    let ready_events = ready_batch.into_parts().0;
    assert!(
        ready_events
            .iter()
            .any(|e| matches!(e, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    let config = fix.runtime.session_config().expect("config");
    assert_eq!(
        config.confirmed_model.as_ref().map(|m| m.id.as_str()),
        Some("gemini-4-carbon")
    );
    assert_eq!(
        config.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("high")
    );

    // Switching to orchestrator removes `thought_level` completely -> confirmed_effort becomes None.
    let rev = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("live snapshot")
        .config_revision;
    let intent = ConfigIntent {
        owner: fix.owner.clone(),
        expected_config_revision: rev,
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", "model").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("configValue", "gemini-pro-orchestrator").unwrap(),
            },
        },
    };
    let egress = fix
        .runtime
        .configure(&intent)
        .expect("configure")
        .expect("egress");
    let wire_req = written(&mut fix.runtime, egress);
    let no_effort = agy_modes_and_config("gemini-pro-orchestrator", &[]);
    let ack = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": wire_req["id"], "result": no_effort})),
            &Mapper,
        )
        .expect("orchestrator response");
    assert!(ack.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Session {
            event: SessionScopedEvent::TurnModel { model_id },
            ..
        } if model_id.as_str() == "gemini-pro-orchestrator"
    )));
    let updated = fix.runtime.session_config().expect("updated config");
    assert_eq!(updated.confirmed_effort, None);
    let rev_after = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("updated live snapshot")
        .config_revision;
    assert_ne!(rev_after, rev);

    // `"Default"` sentinel advertised by an agent is stripped and never sent on the wire.
    let with_default = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "config_option_update",
                "configOptions": [{
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "type": "select",
                    "currentValue": "gemini-pro-orchestrator",
                    "options": [
                        {"value": "Default", "name": "Default"},
                        {"value": "gemini-pro-orchestrator", "name": "Orchestrator"}
                    ]
                }]
            }
        }
    });
    let update_batch = fix
        .runtime
        .ingest(&frame(with_default), &Mapper)
        .expect("config_option_update with Default");
    assert!(matches!(
        update_batch.into_parts().0.as_slice(),
        [AdapterEvent::Absorbed]
    ));
    let rev_default = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("snapshot with Default")
        .config_revision;
    let default_intent = ConfigIntent {
        owner: fix.owner.clone(),
        expected_config_revision: rev_default,
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", "model").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("configValue", "Default").unwrap(),
            },
        },
    };
    assert!(
        fix.runtime
            .configure(&default_intent)
            .expect("strip Default")
            .is_none()
    );
}

#[test]
fn mode_governed_access_switches_mode_and_enforces_safety_honestly() {
    let mut fix = antigravity_runtime("access-modes");
    open_agy_session(&mut fix);

    // FullAccess is never admitted by Antigravity's access policy.
    let refused = fix.runtime.command(AdapterCommand::Prompt {
        prompt: Prompt::new("prompt", "nope").unwrap(),
        client_message_id: RequiredText::new("msg", "m-full").unwrap(),
        access_mode: SessionAccessMode::FullAccess,
    });
    assert_eq!(refused.err(), Some(AdapterRuntimeError::UnsupportedCommand));

    // AcceptEdits switches mode to `accept-edits`, then allows Edit without false safety violation.
    let set_mode = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "edit file").unwrap(),
            client_message_id: RequiredText::new("msg", "m-edit").unwrap(),
            access_mode: SessionAccessMode::AcceptEdits,
        })
        .expect("set_mode before prompt");
    let set_wire = written(&mut fix.runtime, set_mode);
    assert_eq!(set_wire["method"], "session/set_mode");
    assert_eq!(set_wire["params"]["modeId"], "accept-edits");

    let prompt_batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": set_wire["id"], "result": {}})),
            &Mapper,
        )
        .expect("mode ack emits prompt");
    let prompt_egress = prompt_batch.into_parts().1.pop().expect("prompt egress");
    let prompt_wire = written(&mut fix.runtime, prompt_egress);
    assert_eq!(prompt_wire["method"], "session/prompt");

    // Edit tool completion succeeds under AcceptEdits without safety violation.
    let edit_done = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-edit-1",
                        "title": "Edit src/lib.rs",
                        "kind": "edit",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("edit completed");
    assert!(
        !edit_done
            .into_parts()
            .0
            .iter()
            .any(|e| matches!(e, AdapterEvent::Error(_)))
    );

    // Unapproved Execute tool completion STILL trips safety under AcceptEdits!
    let exec_violation = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-exec-1",
                        "title": "Run shell",
                        "kind": "execute",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("exec trips safety");
    assert!(exec_violation.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if code.as_str() == "acceptEditsSafetyViolation"
    )));
}

#[test]
fn eight_concurrent_elicitations_are_admitted_and_ninth_is_refused_until_written() {
    let mut fix = antigravity_runtime("elicitations");
    open_agy_session(&mut fix);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "ask 8 questions").unwrap(),
            client_message_id: RequiredText::new("msg", "m-elicit").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    let mut request_ids = Vec::new();
    for i in 1..=8 {
        let batch = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": format!("elicit-{i}"),
                    "method": "elicitation/create",
                    "params": {
                        "sessionId": SESSION,
                        "mode": "form",
                        "message": format!("Subagent question {i}"),
                        "requestedSchema": {
                            "type": "object",
                            "properties": {
                                "q0": {"type": "string", "title": "Choice", "enum": ["yes", "no"]},
                                "q0_other": {"type": "string", "title": "Other"}
                            }
                        }
                    }
                })),
                &Mapper,
            )
            .expect("admit elicitation");
        let (events, egresses) = batch.into_parts();
        assert!(egresses.is_empty());
        let Some(AdapterEvent::PermissionRequest {
            external_request_id,
            ..
        }) = events.first()
        else {
            panic!("expected PermissionRequest for elicitation {i}");
        };
        request_ids.push(external_request_id.clone());
    }

    // 9th concurrent elicitation while all 8 are pending is refused immediately.
    let ninth = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "elicit-9",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "mode": "form",
                    "message": "Overflow",
                    "requestedSchema": {
                        "type": "object",
                        "properties": { "q0": {"type": "string", "enum": ["a"]} }
                    }
                }
            })),
            &Mapper,
        )
        .expect("9th refused");
    let (events, egresses) = ninth.into_parts();
    assert!(events.is_empty());
    assert_eq!(wire(&egresses[0])["result"]["action"], "cancel");

    // Writing a decline on the 1st retires it so a new elicitation is admitted.
    let decline = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_ids[0].as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::Deny(None),
        })
        .expect("decline first");
    fix.runtime
        .commit_mandatory_egress(decline.token())
        .expect("commit");
    written(&mut fix.runtime, decline);

    let tenth = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "elicit-10",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "mode": "form",
                    "message": "Now fits",
                    "requestedSchema": {
                        "type": "object",
                        "properties": { "q0": {"type": "string", "enum": ["a"]} }
                    }
                }
            })),
            &Mapper,
        )
        .expect("10th admitted");
    assert!(matches!(
        tenth.into_parts().0.first(),
        Some(AdapterEvent::PermissionRequest { .. })
    ));
}

#[test]
fn fs_read_text_file_reads_bounded_workspace_slices_and_refuses_unsafe_targets() {
    let mut fix = antigravity_runtime("fs-read");
    open_agy_session(&mut fix);

    let sample = fix.root.join("notes.txt");
    std::fs::write(&sample, "line1\nline2\nline3\nline4\n").expect("write sample");
    let binary = fix.root.join("bin.dat");
    std::fs::write(&binary, b"\x00\xff\xfe\x01").expect("write binary");
    let oversized = fix.root.join("huge.txt");
    std::fs::write(&oversized, "a".repeat(512 * 1024 + 10)).expect("write huge");
    let outside_dir = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-outside-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&outside_dir).expect("outside dir");
    let outside = outside_dir.join("secret.txt");
    std::fs::write(&outside, "secret").expect("write outside");

    // 1. Valid whole-file read via native path.
    let read_all = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 40,
                "method": "fs/read_text_file",
                "params": { "sessionId": SESSION, "path": sample.to_string_lossy() }
            })),
            &Mapper,
        )
        .expect("read all");
    assert_eq!(
        wire(&read_all.into_parts().1[0])["result"]["content"],
        "line1\nline2\nline3\nline4\n"
    );

    // 2. Bounded 1-based line + limit slice.
    let slice = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 41,
                "method": "fs/read_text_file",
                "params": {
                    "sessionId": SESSION,
                    "path": sample.to_string_lossy(),
                    "line": 2,
                    "limit": 2
                }
            })),
            &Mapper,
        )
        .expect("read slice");
    assert_eq!(
        wire(&slice.into_parts().1[0])["result"]["content"],
        "line2\nline3\n"
    );

    // 3. Invalid params (unknown key / line 0) -> -32602.
    let bad_params = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "fs/read_text_file",
                "params": { "sessionId": SESSION, "path": sample.to_string_lossy(), "line": 0 }
            })),
            &Mapper,
        )
        .expect("bad params");
    assert_eq!(wire(&bad_params.into_parts().1[0])["error"]["code"], -32602);

    // 4. Outside root, traversal, UNC, binary, oversized -> -32000 (and no path leakage).
    for (id, target) in [
        (43, outside.to_string_lossy().into_owned()),
        (
            44,
            format!("{}\\..\\secret.txt", fix.root.to_string_lossy()),
        ),
        (45, r"\\server\share\notes.txt".to_owned()),
        (46, binary.to_string_lossy().into_owned()),
        (47, oversized.to_string_lossy().into_owned()),
    ] {
        let resp = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "fs/read_text_file",
                    "params": { "sessionId": SESSION, "path": target }
                })),
                &Mapper,
            )
            .expect("refused response");
        let reply = wire(&resp.into_parts().1[0]);
        assert_eq!(reply["error"]["code"], -32000, "target {id}");
        assert!(
            !reply["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("secret.txt")
        );
    }

    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn resume_session_sends_session_resume_and_opens_without_loaded_flag() {
    let mut fix = antigravity_runtime("resume-session");
    init_agy(&mut fix.runtime);

    let resume = fix
        .runtime
        .command(AdapterCommand::ResumeSession {
            external_session_id: ExternalId::new("sessionId", "agy-resume-42").unwrap(),
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("resume session");
    let wire_req = written(&mut fix.runtime, resume);
    assert_eq!(wire_req["method"], "session/resume");
    assert_eq!(wire_req["params"]["sessionId"], "agy-resume-42");

    let mut result = agy_modes_and_config("gemini-4-neon", &["high"]);
    result["sessionId"] = json!("agy-resume-42");
    let ready = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": wire_req["id"], "result": result})),
            &Mapper,
        )
        .expect("resume response");
    let ready_events = ready.into_parts().0;
    assert!(matches!(
        ready_events.as_slice(),
        [
            AdapterEvent::SessionReady { loaded: false, .. },
            AdapterEvent::Session {
                event: SessionScopedEvent::TurnModel { model_id },
                ..
            }
        ] if model_id.as_str() == "gemini-4-neon"
    ));
}

#[test]
fn unsolicited_config_option_and_mode_updates_hydrate_and_publish_live_config() {
    let mut fix = antigravity_runtime("config-hydrate");
    init_agy(&mut fix.runtime);

    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    let open_wire = written(&mut fix.runtime, open);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": open_wire["id"],
                "result": { "sessionId": SESSION, "configOptions": [] }
            })),
            &Mapper,
        )
        .expect("empty config response");
    assert!(fix.runtime.config_hydrating());

    // First config_option_update clears hydrating, populates ConfigChannel, and emits TurnModel.
    let updated_cfg = agy_modes_and_config("gemini-4-carbon", &["low", "medium", "high"]);
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "config_option_update",
                        "configOptions": updated_cfg["configOptions"]
                    }
                }
            })),
            &Mapper,
        )
        .expect("config_option_update");
    assert!(!fix.runtime.config_hydrating());
    let events = batch.into_parts().0;
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::Absorbed)));
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::Session {
            event: SessionScopedEvent::TurnModel { model_id },
            ..
        } if model_id.as_str() == "gemini-4-carbon"
    )));
    let live = fix.channel.live_snapshot(&fix.owner).expect("live config");
    assert_eq!(
        live.config.confirmed_model.as_ref().map(|m| m.id.as_str()),
        Some("gemini-4-carbon")
    );
    assert_eq!(
        live.config.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("low")
    );

    // current_mode_update updates mode idempotently and publishes to ConfigChannel.
    let mode_batch = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "current_mode_update",
                        "currentModeId": "plan"
                    }
                }
            })),
            &Mapper,
        )
        .expect("current_mode_update");
    assert!(matches!(
        mode_batch.into_parts().0.as_slice(),
        [AdapterEvent::Absorbed]
    ));
    let live_after = fix.channel.live_snapshot(&fix.owner).expect("mode config");
    assert_eq!(live_after.config.current_mode(), Some("plan"));
}

#[test]
fn config_options_bounds_cap_options_choices_and_labels() {
    let mut fix = antigravity_runtime("config-bounds");
    init_agy(&mut fix.runtime);

    // 1. >16 options are capped to MAX_STANDARD_ACP_CONFIG_OPTIONS (16) with labels <= 256 chars.
    let long_label = "A".repeat(400);
    let many_options: Vec<Value> = (0..24)
        .map(|i| {
            json!({
                "id": format!("opt-{i}"),
                "name": format!("Option {i} {long_label}"),
                "type": "select",
                "currentValue": "val-0",
                "options": [
                    {"value": "val-0", "name": format!("Choice 0 {long_label}")},
                    {"value": "val-1", "name": "Choice 1"}
                ]
            })
        })
        .collect();

    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    let open_wire = written(&mut fix.runtime, open);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": open_wire["id"],
                "result": { "sessionId": SESSION, "configOptions": many_options }
            })),
            &Mapper,
        )
        .expect("bounded config response");

    let cfg = fix.runtime.session_config().expect("bounded config");
    assert_eq!(cfg.config_options.as_slice().len(), 16);
    let first = &cfg.config_options.as_slice()[0];
    assert!(first.name.as_str().chars().count() <= 256);

    // 2. >96 choices in one option are capped to MAX_STANDARD_ACP_CHOICES (96) with labels <= 256 chars.
    let many_choices: Vec<Value> = (0..110)
        .map(|i| {
            let name = if i == 0 {
                format!("Choice {i} {long_label}")
            } else {
                format!("Choice {i}")
            };
            json!({"value": format!("val-{i}"), "name": name})
        })
        .collect();
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "config_option_update",
                        "configOptions": [{
                            "id": "wide-opt",
                            "name": format!("Wide {long_label}"),
                            "type": "select",
                            "currentValue": "val-0",
                            "options": many_choices
                        }]
                    }
                }
            })),
            &Mapper,
        )
        .expect("wide choices config_option_update");

    let wide = fix.runtime.session_config().expect("wide config");
    assert_eq!(wide.config_options.as_slice().len(), 1);
    match &wide.config_options.as_slice()[0].kind {
        sage_acp_protocol::session_config::ConfigKind::Select { options, .. } => match options {
            sage_acp_protocol::session_config::Choices::Flat(choices) => {
                assert_eq!(choices.as_slice().len(), 96);
                assert!(choices.as_slice()[0].name.as_str().chars().count() <= 256);
            }
            _ => panic!("expected flat choices"),
        },
        _ => panic!("expected select kind"),
    }
}

#[test]
fn unsolicited_mode_escalation_fails_closed_while_narrowing_is_admitted() {
    let mut fix = antigravity_runtime("mode-escalation");
    open_agy_session(&mut fix);

    // Capabilities reflect installed dynamic config counts for Antigravity.
    let caps = fix.runtime.capabilities().expect("caps");
    assert_eq!(caps.config_count, 3);
    assert_eq!(caps.model_count, 3);

    // Spontaneous narrowing (`default` -> `plan`) is admitted.
    let narrow = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": { "sessionUpdate": "current_mode_update", "currentModeId": "plan" }
                }
            })),
            &Mapper,
        )
        .expect("narrowing admitted");
    assert!(matches!(
        narrow.into_parts().0.as_slice(),
        [AdapterEvent::Absorbed]
    ));
    assert_eq!(
        fix.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );

    // Unsolicited upward escalation (`plan` -> `auto`) via current_mode_update fails closed.
    let escalate_mode = fix.runtime.ingest(
        &frame(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": { "sessionUpdate": "current_mode_update", "currentModeId": "auto" }
            }
        })),
        &Mapper,
    );
    assert_eq!(escalate_mode.err(), Some(AdapterRuntimeError::Frame));
    assert_eq!(
        fix.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );

    // Unsolicited upward escalation (`plan` -> `auto`) via config_option_update fails closed.
    let escalate_opt = fix.runtime.ingest(
        &frame(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "config_option_update",
                    "configOptions": [{
                        "id": "mode",
                        "name": "Mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": "auto",
                        "options": [
                            {"value": "plan", "name": "Plan"},
                            {"value": "auto", "name": "Auto"}
                        ]
                    }]
                }
            }
        })),
        &Mapper,
    );
    assert_eq!(escalate_opt.err(), Some(AdapterRuntimeError::Frame));
    assert_eq!(
        fix.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );
}

#[test]
fn plan_mode_allows_fetch_and_other_while_blocking_mutating_tools_and_config_pending_races() {
    let mut fix = antigravity_runtime("plan-tools");
    open_agy_session(&mut fix);

    // While a ConfigMutation is in flight, prompt_with_mode refuses to race SetMode.
    let rev = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("snapshot")
        .config_revision;
    let cfg_egress = fix
        .runtime
        .configure(&ConfigIntent {
            owner: fix.owner.clone(),
            expected_config_revision: rev,
            mutation: ConfigMutation::Option {
                config_id: ConfigId::new("configId", "thought_level").unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("configValue", "high").unwrap(),
                },
            },
        })
        .expect("configure")
        .expect("egress");
    let cfg_wire = written(&mut fix.runtime, cfg_egress);
    let racing_prompt = fix.runtime.command(AdapterCommand::Prompt {
        prompt: Prompt::new("prompt", "plan").unwrap(),
        client_message_id: RequiredText::new("msg", "m-race").unwrap(),
        access_mode: SessionAccessMode::Plan,
    });
    assert_eq!(racing_prompt.err(), Some(AdapterRuntimeError::Operation));

    // Finish the in-flight config mutation.
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": cfg_wire["id"],
                "result": agy_modes_and_config("gemini-4-neon", &["high"])
            })),
            &Mapper,
        )
        .expect("config ack");

    // Enter Plan mode and verify Fetch & Other complete without false planSafetyViolation.
    let set_plan = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "research plan").unwrap(),
            client_message_id: RequiredText::new("msg", "m-plan").unwrap(),
            access_mode: SessionAccessMode::Plan,
        })
        .expect("set plan");
    let set_wire = written(&mut fix.runtime, set_plan);
    let prompt_batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": set_wire["id"], "result": {}})),
            &Mapper,
        )
        .expect("set_mode ack");
    let prompt_wire = written(
        &mut fix.runtime,
        prompt_batch.into_parts().1.into_iter().next().unwrap(),
    );

    for (tid, kind) in [("t-fetch", "fetch"), ("t-other", "other")] {
        let batch = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": tid,
                            "title": tid,
                            "kind": kind,
                            "status": "completed"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("non-mutating tool in Plan");
        let (events, egress) = batch.into_parts();
        assert!(egress.is_empty(), "Plan must not cancel {kind}");
        assert!(!events.iter().any(|e| matches!(e, AdapterEvent::Error(_))));
    }

    // Mutating Execute tool in Plan mode still trips planSafetyViolation.
    let bad_exec = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "t-exec",
                        "title": "Run shell",
                        "kind": "execute",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("plan safety violation");
    let (events, egress) = bad_exec.into_parts();
    assert!(!egress.is_empty());
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::Error(_))));
    assert!(prompt_wire["id"].is_u64());
}

#[test]
fn initial_model_error_rejects_and_load_session_preserves_available_commands() {
    // 1. Initial model JSON-RPC error returns ConfigMutationRejected rather than silently succeeding.
    let mut err_fix = antigravity_runtime("init-model-err");
    init_agy(&mut err_fix.runtime);
    let open = err_fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: err_fix.root.to_string_lossy().into_owned(),
            model: Some(ModelId::new("modelId", "gemini-4-carbon").unwrap()),
        })
        .expect("new session");
    let open_wire = written(&mut err_fix.runtime, open);
    let mut result = agy_modes_and_config("gemini-4-neon", &["high"]);
    result["sessionId"] = json!(SESSION);
    let set_model = err_fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": open_wire["id"], "result": result})),
            &Mapper,
        )
        .expect("initial model set");
    let set_wire = written(
        &mut err_fix.runtime,
        set_model.into_parts().1.into_iter().next().unwrap(),
    );
    let rejected = err_fix.runtime.ingest(
        &frame(json!({
            "jsonrpc": "2.0",
            "id": set_wire["id"],
            "error": {"code": -32602, "message": "unknown model"}
        })),
        &Mapper,
    );
    assert_eq!(
        rejected.err(),
        Some(AdapterRuntimeError::ConfigMutationRejected)
    );

    // 2. available_commands_update during session/load replay is preserved on open.
    let mut load_fix = antigravity_runtime("load-commands");
    init_agy(&mut load_fix.runtime);
    let load = load_fix
        .runtime
        .command(AdapterCommand::LoadSession {
            external_session_id: ExternalId::new("sessionId", "agy-load-cmds").unwrap(),
        })
        .expect("load session");
    let load_wire = written(&mut load_fix.runtime, load);
    load_fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-load-cmds",
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": [
                            {"name": "plan", "description": "Enter plan mode"},
                            {"name": "compact", "description": "Compact context"}
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .expect("commands during load");
    load_fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": load_wire["id"],
                "result": agy_modes_and_config("gemini-4-neon", &["high"])
            })),
            &Mapper,
        )
        .expect("load complete");
    let state = load_fix.runtime.available_commands().snapshot();
    assert_eq!(state.commands.len(), 2);
}

#[test]
fn fs_read_text_file_rejects_reparse_points_and_trailing_slash_paths() {
    let mut fix = antigravity_runtime("fs-reparse");
    open_agy_session(&mut fix);

    let sub = fix.root.join("real_dir");
    std::fs::create_dir_all(&sub).unwrap();
    let sample = sub.join("notes.txt");
    std::fs::write(&sample, "secret-inside\n").unwrap();

    // Trailing slash on file path fails closed (-32000).
    for suffix in ["/", "\\"] {
        let resp = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 60,
                    "method": "fs/read_text_file",
                    "params": {
                        "sessionId": SESSION,
                        "path": format!("{}{suffix}", sample.to_string_lossy())
                    }
                })),
                &Mapper,
            )
            .expect("trailing slash refused");
        assert_eq!(wire(&resp.into_parts().1[0])["error"]["code"], -32000);
    }

    // In-workspace and outside-workspace reparse points targeting an in-workspace dir fail closed.
    let inside_link = fix.root.join("inside_link");
    let outside_dir =
        std::env::temp_dir().join(format!("sage-m2-link-out-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_link = outside_dir.join("outside_link");

    #[cfg(windows)]
    let make_link = |link: &PathBuf, target: &PathBuf| {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .expect("mklink /J")
            .success()
    };
    #[cfg(not(windows))]
    let make_link =
        |link: &PathBuf, target: &PathBuf| std::os::unix::fs::symlink(target, link).is_ok();

    assert!(make_link(&inside_link, &sub), "create inside link");
    assert!(make_link(&outside_link, &sub), "create outside link");

    for (id, link_file) in [
        (61, inside_link.join("notes.txt")),
        (62, outside_link.join("notes.txt")),
    ] {
        let resp = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "fs/read_text_file",
                    "params": { "sessionId": SESSION, "path": link_file.to_string_lossy() }
                })),
                &Mapper,
            )
            .expect("reparse read refused");
        assert_eq!(
            wire(&resp.into_parts().1[0])["error"]["code"],
            -32000,
            "reparse point {id} must fail closed"
        );
    }

    let _ = std::fs::remove_dir(&inside_link);
    let _ = std::fs::remove_dir(&outside_link);
    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn session_list_parses_rfc3339_offsets_and_millisecond_timestamps() {
    let mut fix = antigravity_runtime("list-timestamps");
    init_agy(&mut fix.runtime);

    let read = fix
        .runtime
        .native_read(&NativeRead::ImportableSessions {
            cursor: None,
            excluded: Vec::new(),
        })
        .expect("importable");
    let wire_req = written(&mut fix.runtime, read);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": wire_req["id"],
                "result": {
                    "sessions": [
                        {
                            "sessionId": "s-offset",
                            "cwd": fix.root.to_string_lossy(),
                            "title": "Offset",
                            "updatedAt": "2026-04-16T05:30:00+05:30"
                        },
                        {
                            "sessionId": "s-ms",
                            "cwd": fix.root.to_string_lossy(),
                            "title": "Millis",
                            "updatedAt": 1776297600000i64
                        }
                    ]
                }
            })),
            &Mapper,
        )
        .expect("list response");
    let Some(NativeRpcReply::SessionsPage(page)) = fix.runtime.take_native_rpc_reply() else {
        panic!("expected SessionsPage");
    };
    assert_eq!(page.sessions.len(), 2);
    // 2026-04-16T05:30:00+05:30 == 2026-04-16T00:00:00Z == 1776297600
    assert_eq!(page.sessions[0].updated_at, 1_776_297_600);
    assert_eq!(page.sessions[1].updated_at, 1_776_297_600);
}

#[test]
fn in_progress_to_pending_tool_update_admits_permission_request_and_completes() {
    let mut fix = antigravity_runtime("tool-pending-perm");
    open_agy_session(&mut fix);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "read README").unwrap(),
            client_message_id: RequiredText::new("msg", "m-read-pending").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    let file_path = fix.root.join("README.md");
    std::fs::write(&file_path, "hello").expect("write readme");
    let path_str = file_path.to_string_lossy().into_owned();

    // 1. Agent opens tool_call directly in `in_progress`.
    let start = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_read_1",
                        "name": "read_file",
                        "args": {"Path": path_str},
                        "status": "in_progress",
                        "kind": "read",
                        "title": "File README.md",
                        "locations": [{"path": path_str}],
                        "rawInput": {"Path": path_str}
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool_call in_progress");
    assert!(start.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(sage_acp_protocol::lifecycle::ToolState::InProgress),
            ..
        }
    )));

    // 2. Agent transitions tool_call_update back to `pending` while awaiting permission.
    let paused = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_read_1",
                        "name": "read_file",
                        "args": {"Path": path_str},
                        "status": "pending",
                        "kind": "read",
                        "title": "File README.md",
                        "locations": [{"path": path_str}],
                        "rawInput": {"Path": path_str}
                    }
                }
            })),
            &Mapper,
        )
        .expect("in_progress -> pending maps to WaitingForApproval");
    assert!(paused.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            lifecycle: sage_acp_protocol::lifecycle::ItemLifecycle::Streaming,
            tool_state: Some(sage_acp_protocol::lifecycle::ToolState::WaitingForApproval),
            ..
        }
    )));

    // 3. Follow-up session/request_permission succeeds while already WaitingForApproval.
    let perm = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "perm-read-1",
                "method": "session/request_permission",
                "params": {
                    "sessionId": SESSION,
                    "toolCall": {
                        "toolCallId": "call_read_1",
                        "title": "File README.md",
                        "kind": "read"
                    },
                    "options": [
                        {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                        {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"}
                    ]
                }
            })),
            &Mapper,
        )
        .expect("permission request admitted");
    let request_id = perm
        .into_parts()
        .0
        .into_iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id),
            _ => None,
        })
        .expect("permission request event");
    let approve = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_id.as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .expect("approve");
    written(&mut fix.runtime, approve);

    // 4. Resumes `in_progress` and settles `completed`.
    let resumed = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_read_1",
                        "status": "in_progress",
                        "kind": "read"
                    }
                }
            })),
            &Mapper,
        )
        .expect("resumed in_progress");
    assert!(resumed.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(sage_acp_protocol::lifecycle::ToolState::InProgress),
            ..
        }
    )));
    let completed = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_read_1",
                        "status": "completed",
                        "kind": "read"
                    }
                }
            })),
            &Mapper,
        )
        .expect("completed read tool");
    assert!(completed.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(sage_acp_protocol::lifecycle::ToolState::Completed),
            ..
        }
    )));
}

#[test]
fn ask_question_elicitation_in_ask_mode_completes_without_protocol_or_safety_failure() {
    let mut fix = antigravity_runtime("ask-question-live");
    open_agy_session(&mut fix);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "ask me A or B").unwrap(),
            client_message_id: RequiredText::new("msg", "m-ask-q").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    // Exact live sequence emitted by `agy acp`: tool_call(in_progress) ->
    // tool_call_update(pending) -> elicitation/create(toolCallId) ->
    // answer -> tool_call_update(in_progress) -> tool_call_update(completed).
    let tool_args = json!({
        "questions": [{
            "is_multi_select": false,
            "options": ["(Recommended) A", "B"],
            "question": "Pick A or B?"
        }]
    });
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_ask_1",
                        "name": "ask_question",
                        "args": tool_args,
                        "status": "in_progress",
                        "kind": "other",
                        "title": "Run ask_question",
                        "rawInput": tool_args
                    }
                }
            })),
            &Mapper,
        )
        .expect("ask_question started");

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_ask_1",
                        "name": "ask_question",
                        "args": tool_args,
                        "status": "pending",
                        "kind": "other",
                        "title": "Run ask_question",
                        "rawInput": tool_args
                    }
                }
            })),
            &Mapper,
        )
        .expect("ask_question paused pending elicitation");

    let elicit = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "1",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "toolCallId": "call_ask_1",
                    "mode": "form",
                    "message": "The agent has a question.",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "q1": {
                                "type": "string",
                                "title": "Pick A or B?",
                                "oneOf": [
                                    {"const": "1", "title": "(Recommended) A"},
                                    {"const": "2", "title": "B"}
                                ]
                            },
                            "q1_other": {
                                "type": "string",
                                "title": "Other",
                                "description": "Optional free-form answer"
                            }
                        }
                    }
                }
            })),
            &Mapper,
        )
        .expect("elicitation admitted");

    let (request_id, user_input) = elicit
        .into_parts()
        .0
        .into_iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                payload:
                    NormalizedPayload::PermissionRequest {
                        user_input: Some(form),
                        ..
                    },
                ..
            } => Some((external_request_id, form)),
            _ => None,
        })
        .expect("question prompt emitted");
    assert_eq!(user_input.questions.as_slice().len(), 1);
    assert!(user_input.questions.as_slice()[0].allows_other);

    let answers = sage_acp_protocol::intent::user_input::UserInputAnswers::new(vec![
        sage_acp_protocol::intent::user_input::UserInputAnswer {
            question_id: RequiredText::new("userInputQuestionId", "q1").unwrap(),
            selected_option: Some(
                RequiredText::new("userInputSelectedOption", "(Recommended) A").unwrap(),
            ),
            selected_options: None,
            text: None,
        },
    ])
    .unwrap();
    let reply = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_id.as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::Answer(answers),
        })
        .expect("answer elicitation");
    let reply_wire = written(&mut fix.runtime, reply);
    assert_eq!(reply_wire["result"]["action"], "accept");
    assert_eq!(reply_wire["result"]["content"]["q1"], "1");

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_ask_1",
                        "status": "in_progress",
                        "kind": "other"
                    }
                }
            })),
            &Mapper,
        )
        .expect("ask_question resumed");

    // Completing ask_question in Ask mode after written elicitation must NOT trip askSafetyViolation.
    let done = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_ask_1",
                        "status": "completed",
                        "kind": "other"
                    }
                }
            })),
            &Mapper,
        )
        .expect("ask_question completed");
    let events = done.into_parts().0;
    assert!(
        !events.iter().any(|e| matches!(e, AdapterEvent::Error(_))),
        "answered elicitation tool must not trigger safety violation: {events:?}"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(sage_acp_protocol::lifecycle::ToolState::Completed),
            ..
        }
    )));
}

#[test]
fn declined_elicitation_still_trips_ask_safety_violation_on_tool_completion() {
    let mut fix = antigravity_runtime("ask-elicitation-declined");
    open_agy_session(&mut fix);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "ask a question").unwrap(),
            client_message_id: RequiredText::new("msg", "m-ask-decline").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_declined_1",
                        "title": "Ask question",
                        "kind": "other",
                        "status": "in_progress"
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool_call");

    let elicit = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "elicit-decline-1",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "toolCallId": "call_declined_1",
                    "mode": "form",
                    "message": "Pick one",
                    "requestedSchema": {
                        "type": "object",
                        "properties": { "q1": { "type": "string", "enum": ["a", "b"] } }
                    }
                }
            })),
            &Mapper,
        )
        .expect("elicitation");
    let request_id = elicit
        .into_parts()
        .0
        .into_iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id),
            _ => None,
        })
        .expect("request id");

    let deny = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_id.as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::Deny(None),
        })
        .expect("deny elicitation");
    fix.runtime
        .commit_mandatory_egress(deny.token())
        .expect("commit deny");
    written(&mut fix.runtime, deny);

    let violation = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_declined_1",
                        "status": "completed",
                        "kind": "other"
                    }
                }
            })),
            &Mapper,
        )
        .expect("completed trips safety");
    assert!(violation.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if code.as_str() == "askSafetyViolation"
    )));
}

#[test]
fn accepted_elicitation_never_authorizes_mutating_execute_tool_completion() {
    let mut fix = antigravity_runtime("ask-elicitation-execute");
    open_agy_session(&mut fix);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "run something").unwrap(),
            client_message_id: RequiredText::new("msg", "m-ask-exec").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_exec_1",
                        "title": "Run shell",
                        "kind": "execute",
                        "status": "in_progress"
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool_call");

    let elicit = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "elicit-exec-1",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "toolCallId": "call_exec_1",
                    "mode": "form",
                    "message": "Pick one",
                    "requestedSchema": {
                        "type": "object",
                        "properties": { "q1": { "type": "string", "enum": ["yes", "no"] } }
                    }
                }
            })),
            &Mapper,
        )
        .expect("elicitation");
    let request_id = elicit
        .into_parts()
        .0
        .into_iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id),
            _ => None,
        })
        .expect("request id");

    let answers = sage_acp_protocol::intent::user_input::UserInputAnswers::new(vec![
        sage_acp_protocol::intent::user_input::UserInputAnswer {
            question_id: RequiredText::new("userInputQuestionId", "q1").unwrap(),
            selected_option: Some(RequiredText::new("userInputSelectedOption", "yes").unwrap()),
            selected_options: None,
            text: None,
        },
    ])
    .unwrap();
    let reply = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_id.as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::Answer(answers),
        })
        .expect("answer elicitation");
    written(&mut fix.runtime, reply);

    let violation = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_exec_1",
                        "status": "completed",
                        "kind": "execute"
                    }
                }
            })),
            &Mapper,
        )
        .expect("execute completion trips safety");
    assert!(violation.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if code.as_str() == "askSafetyViolation"
    )));
}

#[test]
fn accepted_elicitation_in_turn_one_does_not_authorize_reused_tool_id_in_turn_two() {
    let mut fix = antigravity_runtime("ask-elicitation-cross-turn");
    open_agy_session(&mut fix);

    // Turn 1: answer an elicitation bound to `call_reused`.
    let prompt1 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 1").unwrap(),
            client_message_id: RequiredText::new("msg", "m-turn-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt 1");
    let p1_wire = written(&mut fix.runtime, prompt1);

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_reused",
                        "title": "Ask question",
                        "kind": "other",
                        "status": "in_progress"
                    }
                }
            })),
            &Mapper,
        )
        .expect("turn 1 tool_call");

    let elicit = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "elicit-turn1",
                "method": "elicitation/create",
                "params": {
                    "sessionId": SESSION,
                    "toolCallId": "call_reused",
                    "mode": "form",
                    "message": "Pick one",
                    "requestedSchema": {
                        "type": "object",
                        "properties": { "q1": { "type": "string", "enum": ["a", "b"] } }
                    }
                }
            })),
            &Mapper,
        )
        .expect("turn 1 elicitation");
    let request_id = elicit
        .into_parts()
        .0
        .into_iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id),
            _ => None,
        })
        .expect("request id");

    let answers = sage_acp_protocol::intent::user_input::UserInputAnswers::new(vec![
        sage_acp_protocol::intent::user_input::UserInputAnswer {
            question_id: RequiredText::new("userInputQuestionId", "q1").unwrap(),
            selected_option: Some(RequiredText::new("userInputSelectedOption", "a").unwrap()),
            selected_options: None,
            text: None,
        },
    ])
    .unwrap();
    let reply = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: sage_acp_protocol::contract::SageServerRequestId::parse(
                request_id.as_str(),
            )
            .unwrap(),
            decision: PermissionDecision::Answer(answers),
        })
        .expect("answer turn 1 elicitation");
    written(&mut fix.runtime, reply);

    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call_reused",
                        "status": "completed",
                        "kind": "other"
                    }
                }
            })),
            &Mapper,
        )
        .expect("turn 1 completed");
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": p1_wire["id"],
                "result": { "stopReason": "end_turn" }
            })),
            &Mapper,
        )
        .expect("turn 1 end");

    // Turn 2: reuse `call_reused` without any new elicitation or permission.
    let prompt2 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 2").unwrap(),
            client_message_id: RequiredText::new("msg", "m-turn-2").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt 2");
    written(&mut fix.runtime, prompt2);

    let violation = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call_reused",
                        "title": "Unapproved tool",
                        "kind": "other",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("reused tool id in turn 2 must trip safety");
    assert!(violation.into_parts().0.iter().any(|e| matches!(
        e,
        AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if code.as_str() == "askSafetyViolation"
    )));
}

#[test]
fn idle_config_and_mode_mutations_emit_only_idle_admissible_events_and_morph_effort() {
    let mut fix = antigravity_runtime("idle-config-events");
    open_agy_session(&mut fix);

    let assert_idle_admissible = |events: &[AdapterEvent]| {
        assert!(
            events.iter().all(|e| matches!(
                e,
                AdapterEvent::Absorbed
                    | AdapterEvent::IgnoredDuplicate
                    | AdapterEvent::IgnoredLate
                    | AdapterEvent::Session { .. }
            )),
            "idle config responses must never emit Acknowledged or turn events: {events:?}"
        );
    };

    // 1. Switch mode to `auto` while idle (reproduces default new chat + Auto mode).
    let rev1 = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("rev1")
        .config_revision;
    let mode_egress = fix
        .runtime
        .configure(&ConfigIntent {
            owner: fix.owner.clone(),
            expected_config_revision: rev1,
            mutation: ConfigMutation::Mode(ConfigId::new("modeId", "auto").unwrap()),
        })
        .expect("configure auto")
        .expect("egress");
    let mode_wire = written(&mut fix.runtime, mode_egress);
    let mode_batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": mode_wire["id"], "result": {}})),
            &Mapper,
        )
        .expect("mode response");
    assert_idle_admissible(mode_batch.events());
    assert!(!fix.runtime.config_pending());
    assert_eq!(
        fix.runtime
            .session_config()
            .as_ref()
            .and_then(|c| c.current_mode()),
        Some("auto")
    );

    // 2. Switch effort to `low` while idle (reproduces Gemini 4 Neon + Low effort).
    let rev2 = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("rev2")
        .config_revision;
    let effort_egress = fix
        .runtime
        .configure(&ConfigIntent {
            owner: fix.owner.clone(),
            expected_config_revision: rev2,
            mutation: ConfigMutation::Option {
                config_id: ConfigId::new("configId", "thought_level").unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("configValue", "low").unwrap(),
                },
            },
        })
        .expect("configure low")
        .expect("egress");
    let effort_wire = written(&mut fix.runtime, effort_egress);
    let low_result = agy_modes_and_config("gemini-4-neon", &["low", "medium", "high", "xhigh"]);
    let effort_batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": effort_wire["id"], "result": low_result})),
            &Mapper,
        )
        .expect("effort response");
    assert_idle_admissible(effort_batch.events());
    assert!(!fix.runtime.config_pending());

    // 3. Switch model Neon -> Carbon -> Orchestrator -> Neon and verify dynamic effort morphs.
    for (target_model, efforts) in [
        ("gemini-4-carbon", &["high", "medium", "low"][..]),
        ("gemini-pro-orchestrator", &[][..]),
        ("gemini-4-neon", &["high", "medium", "low", "xhigh"][..]),
    ] {
        let rev = fix
            .channel
            .live_snapshot(&fix.owner)
            .expect("rev")
            .config_revision;
        let egress = fix
            .runtime
            .configure(&ConfigIntent {
                owner: fix.owner.clone(),
                expected_config_revision: rev,
                mutation: ConfigMutation::Option {
                    config_id: ConfigId::new("configId", "model").unwrap(),
                    value: ConfigValue::Select {
                        value: ConfigId::new("configValue", target_model).unwrap(),
                    },
                },
            })
            .expect("switch model")
            .expect("egress");
        let wire_req = written(&mut fix.runtime, egress);
        let next_cfg = agy_modes_and_config(target_model, efforts);
        let batch = fix
            .runtime
            .ingest(
                &frame(json!({"jsonrpc": "2.0", "id": wire_req["id"], "result": next_cfg})),
                &Mapper,
            )
            .expect("model switch response");
        assert_idle_admissible(batch.events());
        let published = fix.channel.live_snapshot(&fix.owner).expect("published");
        let effort_opt = published
            .config
            .config_options
            .as_slice()
            .iter()
            .find(|o| o.id.as_str() == "thought_level");
        if efforts.is_empty() {
            assert!(
                effort_opt.is_none(),
                "orchestrator must omit thought_level option"
            );
        } else {
            let Some(sage_acp_protocol::session_config::ConfigKind::Select {
                options: sage_acp_protocol::session_config::Choices::Flat(choices),
                ..
            }) = effort_opt.map(|o| &o.kind)
            else {
                panic!("expected flat thought_level choices for {target_model}");
            };
            assert_eq!(choices.as_slice().len(), efforts.len());
        }
    }
}

#[test]
fn command_channel_publish_reannounces_commands_received_during_activation() {
    let mut fix = antigravity_runtime("commands-publish");
    let commands = Arc::new(crate::acp::slash_commands::CommandChannel::default());
    let notices = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let notices_sink = Arc::clone(&notices);
    commands.set_sink(Arc::new(move |notice| {
        notices_sink.lock().unwrap().push(notice.revision);
    }));
    commands.reserve(fix.owner.clone());
    fix.runtime
        .attach_commands(fix.owner.clone(), Arc::clone(&commands));

    open_agy_session(&mut fix);

    fix.runtime
        .receive_command_update(&frame(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "goal", "description": "Run until done."},
                        {"name": "compact", "description": "Compact history."},
                        {"name": "plan", "description": "Plan carefully."},
                        {"name": "swarm", "description": "Run a swarm."}
                    ]
                }
            }
        })))
        .expect("receive_command_update");

    assert_eq!(notices.lock().unwrap().as_slice(), &[1]);
    // Simulates RuntimeSlot::publish_start re-announcing once the slot becomes Claimed.
    commands.publish(&fix.owner);
    assert_eq!(notices.lock().unwrap().as_slice(), &[1, 1]);
    let snap = commands
        .snapshot(&fix.owner)
        .expect("command state")
        .snapshot();
    assert_eq!(snap.revision, 1);
    assert_eq!(snap.commands.len(), 4);
    assert!(snap.commands.iter().any(|c| c.name == "plan"));
    assert!(snap.commands.iter().any(|c| c.name == "swarm"));
}
