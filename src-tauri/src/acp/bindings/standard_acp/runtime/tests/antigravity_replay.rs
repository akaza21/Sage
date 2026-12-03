//! Milestone 4 (`AGY-10`) deterministic NDJSON replay suite for `antigravity-acp`:
//! - Materializes `<workspace>`, `<workspace_uri>`, and `<foreign_workspace>` placeholders
//!   from sanitized `src-tauri/tests/fixtures/harness-traces/antigravity/*/frames.jsonl`
//!   files into disposable temp directories on disk.
//! - Covers all 7 spec §6.3 scenarios, barrier-gated multi-thread concurrency/steer/cancel/EOF
//!   tests (ZERO sleeps, ZERO retries), security/path-containment checks, durable SQLite
//!   `acp_turn_terminal_reasons` `'usageLimit'` persistence, and an explicit `#[ignore]` live
//!   `agy.exe` end-to-end smoke test.

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Barrier, mpsc},
    thread,
};

use serde_json::{Value, json};

use crate::{
    acp::{
        bindings::{
            adapter::{
                AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution,
                HarnessAdapter, ResourceMapper,
            },
            runtime::{NativeRuntime, RuntimeFactory},
            standard_acp::{
                AntigravityBindingRegistration, StandardAcpBindingSource,
                StandardAcpRuntimeFactory, custom_executable::write_test_executable,
                runtime::ingress::path_norm::normalize_acp_path_lexical,
            },
        },
        goal::{NativeRead, NativeRpcReply},
        mcp::McpAdmission,
        session_config::ConfigChannel,
        store::{
            AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner,
            TurnTerminalReasonCommand, apply_adapter_inbound_batch, load_chat_page,
        },
        transcript_quote::Prompt,
    },
    harness_discovery::{
        DisplayVersionCache, discover_installed_harness_presence_with_overrides,
        enrich_installed_harness_versions,
    },
    project_registry::ProjectRootAuthority,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId,
        SageProjectId, SageRootId, SageServerRequestId, SageTurnId, SchemaVersionV1,
    },
    intent::{
        CapabilitySnapshotV1, ExternalId, NormalizedPayload, SafeResourceRef,
        UnavailableResourceReason, session_event::SessionScopedEvent, user_input::UserInputAnswers,
    },
    lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::{Choices, ConfigId, ConfigIntent, ConfigKind, ConfigMutation, ConfigValue},
};
use sage_domain::harness::OfferedAuthKind;

use super::{frame, wire, written};

const TRACES_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/harness-traces/antigravity"
);

#[derive(Debug, Clone)]
struct TraceLine {
    direction: String,
    frame: Value,
}

fn uri_encoded_workspace(path: &Path) -> String {
    let simplified = sage_core::win32_path::simplified(path);
    let raw = simplified.to_string_lossy().replace('\\', "/");
    if raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':' {
        let drive = (raw.as_bytes()[0] as char).to_ascii_lowercase();
        format!("/{drive}%3A{}", &raw[2..])
    } else {
        raw
    }
}

fn materialize_value(value: Value, workspace: &str, workspace_uri: &str, foreign: &str) -> Value {
    match value {
        Value::String(text) => Value::String(
            text.replace("<workspace_uri>", workspace_uri)
                .replace("<foreign_workspace>", foreign)
                .replace("<workspace>", workspace),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| materialize_value(item, workspace, workspace_uri, foreign))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, materialize_value(v, workspace, workspace_uri, foreign)))
                .collect(),
        ),
        other => other,
    }
}

fn load_trace(scenario: &str, workspace: &Path, foreign: &Path) -> Vec<TraceLine> {
    let path = Path::new(TRACES_DIR).join(scenario).join("frames.jsonl");
    let raw = std::fs::read_to_string(&path).expect("fixture frames.jsonl readable");
    let ws = sage_core::win32_path::simplified(workspace)
        .to_string_lossy()
        .into_owned();
    let ws_uri = uri_encoded_workspace(workspace);
    let foreign_str = sage_core::win32_path::simplified(foreign)
        .to_string_lossy()
        .into_owned();
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parsed: Value = serde_json::from_str(line).expect("valid trace json");
            let direction = parsed["direction"].as_str().expect("direction").to_owned();
            let frame = materialize_value(parsed["frame"].clone(), &ws, &ws_uri, &foreign_str);
            TraceLine { direction, frame }
        })
        .collect()
}

fn inbound_response(lines: &[TraceLine], id: u64) -> Value {
    lines
        .iter()
        .find(|line| {
            line.direction == "in"
                && line.frame.get("method").is_none()
                && line.frame.get("id").and_then(Value::as_u64) == Some(id)
        })
        .unwrap_or_else(|| panic!("missing inbound response id={id}"))
        .frame
        .clone()
}

fn inbound_frames(lines: &[TraceLine]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line.direction == "in")
        .map(|line| line.frame.clone())
        .collect()
}

struct WorkspaceMapper {
    root: PathBuf,
    root_id: SageRootId,
}

impl ResourceMapper for WorkspaceMapper {
    fn map_existing(&self, path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let normalized =
            normalize_acp_path_lexical(path).ok_or(UnavailableResourceReason::Foreign)?;
        let root_simple = sage_core::win32_path::simplified(&self.root);
        let candidate_simple = sage_core::win32_path::simplified(&normalized);
        let root_str = root_simple.to_string_lossy().replace('\\', "/");
        let cand_str = candidate_simple.to_string_lossy().replace('\\', "/");
        let prefix = format!("{}/", root_str.trim_end_matches('/'));
        let rel = if cfg!(windows) {
            let lower_cand = cand_str.to_ascii_lowercase();
            let lower_pref = prefix.to_ascii_lowercase();
            if !lower_cand.starts_with(&lower_pref) {
                return Err(UnavailableResourceReason::Foreign);
            }
            &cand_str[prefix.len()..]
        } else {
            cand_str
                .strip_prefix(&prefix)
                .ok_or(UnavailableResourceReason::Foreign)?
        };
        SafeResourceRef::new(self.root_id.clone(), rel.to_owned())
            .map_err(|_| UnavailableResourceReason::Unsupported)
    }
}

struct ReplayHarness {
    base: PathBuf,
    root: PathBuf,
    foreign: PathBuf,
    registration: Arc<AntigravityBindingRegistration>,
    runtime: NativeRuntime,
    owner: RuntimeOwner,
    channel: Arc<ConfigChannel>,
    mapper: WorkspaceMapper,
}

impl Drop for ReplayHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl ReplayHarness {
    fn new(label: &str) -> Self {
        let base = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-agy-m4-{label}-{}", uuid::Uuid::new_v4()));
        let root = base.join("workspace");
        let foreign = base.join("foreign");
        std::fs::create_dir_all(&root).expect("workspace");
        std::fs::create_dir_all(&foreign).expect("foreign");
        let root = root.canonicalize().expect("canonical workspace");
        let foreign = foreign.canonicalize().expect("canonical foreign");

        let exe_name = if cfg!(windows) { "agy.exe" } else { "agy" };
        let executable = base.join(exe_name);
        write_test_executable(&executable, b"synthetic-agy-m4");

        let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
            &executable,
            "1.5.19",
        ));
        let binding = registration.admitted().expect("admitted");
        let project_id = SageProjectId::parse(format!("project-m4-{label}")).unwrap();
        let chat_id = SageChatId::parse(format!("chat-m4-{label}")).unwrap();
        let session_id = SageAgentSessionId::parse(format!("session-m4-{label}")).unwrap();
        let root_id = SageRootId::parse(format!("root-m4-{label}")).unwrap();
        let epoch = RuntimeEpoch::new(1).unwrap();
        let project_root = ProjectRootAuthority::for_test(
            project_id.clone(),
            ProjectGeneration::ZERO,
            root_id.clone(),
            &root,
        )
        .expect("project root");

        let source: Arc<dyn StandardAcpBindingSource> = registration.clone();
        let mut runtime = Box::new(StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
            source,
            binding,
            project_root,
            Vec::new(),
            McpAdmission::default(),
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
        let mapper = WorkspaceMapper {
            root: root.clone(),
            root_id,
        };
        Self {
            base,
            root,
            foreign,
            registration,
            runtime,
            owner,
            channel,
            mapper,
        }
    }

    fn root_str(&self) -> String {
        sage_core::win32_path::simplified(&self.root)
            .to_string_lossy()
            .into_owned()
    }
}

#[test]
fn replay_scenario_1_smoke_turn_with_fs_read_diff_and_turn_spend() {
    let mut h = ReplayHarness::new("s1-smoke");
    std::fs::create_dir_all(h.root.join("src")).expect("src dir");
    let lib_rs = h.root.join("src").join("lib.rs");
    std::fs::write(&lib_rs, "pub fn answer() -> u32 {\n    41\n}\n").expect("write lib.rs");

    let lines = load_trace("smoke-turn", &h.root, &h.foreign);

    // 1. Initialize handshake: verify auth.terminal=true, readTextFile=true, writeTextFile=false.
    let init_egress = h.runtime.command(AdapterCommand::Initialize).expect("init");
    let init_wire = written(&mut h.runtime, init_egress);
    assert_eq!(
        init_wire["params"]["clientCapabilities"]["auth"]["terminal"],
        true
    );
    assert_eq!(
        init_wire["params"]["clientCapabilities"]["fs"]["readTextFile"],
        true
    );
    assert_eq!(
        init_wire["params"]["clientCapabilities"]["fs"]["writeTextFile"],
        false
    );

    let init_batch = h
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .expect("init response");
    assert!(matches!(
        init_batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    // 2. session/new
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .expect("new session");
    written(&mut h.runtime, open);
    let ready = h
        .runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .expect("session ready");
    assert!(
        ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );

    // 3. session/prompt (AcceptEdits mode for native workspace edits) and stream all frames.
    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Update src/lib.rs answer to 42.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-smoke-1").unwrap(),
            access_mode: SessionAccessMode::AcceptEdits,
        })
        .expect("prompt");
    written(&mut h.runtime, prompt);

    let mut saw_usage_1m = false;
    let mut saw_thought = false;
    let mut saw_fs_read_reply = false;
    let mut saw_file_pair = false;
    let mut saw_diff = false;
    let mut saw_spend = None;
    let mut saw_completed = false;

    for inbound in inbound_frames(&lines).into_iter().skip(2) {
        let batch = h
            .runtime
            .ingest(&frame(inbound.clone()), &h.mapper)
            .expect("ingest");
        let (events, egress) = batch.into_parts();
        if inbound.get("method").and_then(Value::as_str) == Some("fs/read_text_file") {
            assert_eq!(egress.len(), 1);
            let reply = wire(&egress[0]);
            assert_eq!(reply["id"], "fs-read-1");
            assert_eq!(
                reply["result"]["content"],
                "pub fn answer() -> u32 {\n    41\n}\n"
            );
            saw_fs_read_reply = true;
        }
        for ev in events {
            match ev {
                AdapterEvent::Usage {
                    payload:
                        NormalizedPayload::Usage {
                            context_window: Some(1_048_576),
                            ..
                        },
                    ..
                } => saw_usage_1m = true,
                AdapterEvent::Item {
                    payload: NormalizedPayload::ThoughtSummary { .. },
                    ..
                } => saw_thought = true,
                AdapterEvent::Item {
                    payload:
                        NormalizedPayload::FileChangeDiff {
                            additions,
                            deletions,
                            ..
                        },
                    ..
                } => {
                    assert_eq!(additions, Some(1));
                    assert_eq!(deletions, Some(1));
                    saw_diff = true;
                }
                AdapterEvent::FilePair {
                    old_text, new_text, ..
                } => {
                    assert!(old_text.contains("41"));
                    assert!(new_text.contains("42"));
                    saw_file_pair = true;
                }
                AdapterEvent::TurnSpend {
                    input_tokens,
                    output_tokens,
                    cache_read_tokens,
                    cost_micros,
                    ..
                } => {
                    saw_spend = Some((input_tokens, output_tokens, cache_read_tokens, cost_micros));
                }
                AdapterEvent::Turn {
                    state: TurnState::Completed,
                    ..
                } => saw_completed = true,
                _ => {}
            }
        }
    }

    let caps = h.runtime.catalog_capabilities().expect("catalog caps");
    assert!(caps.native_session_compact);
    assert!(caps.goal.set);
    assert!(saw_usage_1m, "usage_update size=1048576");
    assert!(saw_thought, "thought summary streamed");
    assert!(saw_fs_read_reply, "fs/read_text_file read real disk file");
    assert!(
        saw_diff && saw_file_pair,
        "native file edit diff + file pair"
    );
    assert_eq!(saw_spend, Some((300, 60, 300, Some(9_000))));
    assert!(saw_completed);
}

#[test]
fn replay_scenario_2_auth_required_multi_method_then_authenticate() {
    let mut h = ReplayHarness::new("s2-auth");
    let lines = load_trace("auth-required", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).expect("init");
    let init_wire = written(&mut h.runtime, init);
    assert_eq!(
        init_wire["params"]["clientCapabilities"]["auth"]["terminal"],
        true
    );
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .expect("init ok");

    // First session/new receives -32000; because 4 untyped agent methods + terminal-login exist,
    // runtime MUST refuse rather than auto-guessing, exposing all 5 methods.
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .expect("new session");
    written(&mut h.runtime, open);
    let err = h
        .runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .err()
        .expect("sign in required");
    assert_eq!(err, AdapterRuntimeError::SignInRequired);

    let detail = h.runtime.refusal_detail().expect("refusal detail");
    let methods = detail.offered_auth_methods();
    assert_eq!(methods.len(), 5);
    assert_eq!(methods[0].id, "oauth-personal");
    assert_eq!(methods[0].kind, OfferedAuthKind::Agent);
    assert_eq!(methods[1].id, "oauth-business");
    assert_eq!(methods[2].id, "gemini-api-key");
    assert_eq!(methods[3].id, "agent-platform");
    assert!(methods[3].description.as_deref().unwrap_or("").len() > 64);
    assert_eq!(methods[4].id, "terminal-login");
    assert_eq!(methods[4].kind, OfferedAuthKind::Terminal);
    assert_eq!(methods[4].terminal_args, ["--login"]);
    assert_eq!(h.registration.offered_auth_methods().len(), 5);

    // After explicit authenticate (id 3) succeeds, a fresh session/new (id 4) opens cleanly
    // and clears recorded sign-in guidance.
    assert!(
        inbound_response(&lines, 3)
            .get("result")
            .is_some_and(Value::is_object)
    );
    let mut recovered = ReplayHarness::new("s2-auth-recovered");
    let init2 = recovered
        .runtime
        .command(AdapterCommand::Initialize)
        .unwrap();
    written(&mut recovered.runtime, init2);
    recovered
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &recovered.mapper)
        .unwrap();
    let open2 = recovered
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: recovered.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut recovered.runtime, open2);
    let mut reopen_reply = inbound_response(&lines, 4);
    reopen_reply["id"] = json!(2);
    let ready = recovered
        .runtime
        .ingest(&frame(reopen_reply), &recovered.mapper)
        .expect("post-auth session/new");
    assert!(
        ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    assert!(recovered.registration.offered_auth_methods().is_empty());
}

#[test]
fn replay_scenario_3_config_options_morphing_and_absent_auto() {
    let mut h = ReplayHarness::new("s3-config");
    let lines = load_trace("config-options", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .unwrap();

    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .unwrap();

    let cfg = h.runtime.session_config().expect("initial config");
    assert_eq!(
        cfg.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("xhigh")
    );
    assert_eq!(cfg.current_mode(), Some("default"));
    // `auto` is absent from availableModes -> Auto prompt must fail closed.
    let auto_err = h.runtime.command(AdapterCommand::Prompt {
        prompt: Prompt::new("prompt", "try auto").unwrap(),
        client_message_id: RequiredText::new("msg", "m-auto").unwrap(),
        access_mode: SessionAccessMode::Auto,
    });
    assert_eq!(
        auto_err.err(),
        Some(AdapterRuntimeError::UnsupportedCommand)
    );

    // Switch model to gemini-4-carbon -> thought_level shrinks to [low, medium, high].
    let rev1 = h
        .channel
        .snapshot(&h.owner)
        .expect("overlay 1")
        .config_revision;
    let set_carbon = h
        .runtime
        .configure(&ConfigIntent {
            owner: h.owner.clone(),
            expected_config_revision: rev1,
            mutation: ConfigMutation::Option {
                config_id: ConfigId::new("configId", "model").unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("configValue", "gemini-4-carbon").unwrap(),
                },
            },
        })
        .expect("configure carbon")
        .expect("egress");
    let carbon_wire = written(&mut h.runtime, set_carbon);
    assert_eq!(carbon_wire["id"], 3);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 3)), &h.mapper)
        .unwrap();
    let cfg_carbon = h.runtime.session_config().expect("carbon config");
    assert_eq!(
        cfg_carbon.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("high")
    );
    let thought_opt = cfg_carbon
        .config_options
        .as_slice()
        .iter()
        .find(|o| o.id.as_str() == "thought_level")
        .expect("thought_level present");
    match &thought_opt.kind {
        ConfigKind::Select {
            options: Choices::Flat(options),
            ..
        } => {
            assert_eq!(options.as_slice().len(), 3);
        }
        other => panic!("expected flat select, got {other:?}"),
    }

    // Switch model to gemini-pro-orchestrator -> thought_level removed, confirmed_effort = None.
    let rev2 = h
        .channel
        .snapshot(&h.owner)
        .expect("overlay 2")
        .config_revision;
    assert_ne!(
        rev1, rev2,
        "ConfigChannel must bump revision after config update"
    );
    let set_orch = h
        .runtime
        .configure(&ConfigIntent {
            owner: h.owner.clone(),
            expected_config_revision: rev2,
            mutation: ConfigMutation::Option {
                config_id: ConfigId::new("configId", "model").unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("configValue", "gemini-pro-orchestrator").unwrap(),
                },
            },
        })
        .expect("configure orchestrator")
        .expect("egress");
    let orch_wire = written(&mut h.runtime, set_orch);
    assert_eq!(orch_wire["id"], 4);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 4)), &h.mapper)
        .unwrap();
    let cfg_orch = h.runtime.session_config().expect("orch config");
    assert_eq!(cfg_orch.confirmed_effort, None);
    assert!(
        !cfg_orch
            .config_options
            .as_slice()
            .iter()
            .any(|o| o.id.as_str() == "thought_level")
    );

    // Apply current_mode_update -> plan, verify ConfigChannel publishes updated mode.
    let mode_update = lines
        .iter()
        .find(|l| {
            l.frame.pointer("/params/update/sessionUpdate") == Some(&json!("current_mode_update"))
        })
        .expect("current_mode_update")
        .frame
        .clone();
    h.runtime.ingest(&frame(mode_update), &h.mapper).unwrap();
    assert_eq!(
        h.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );
    assert_eq!(
        h.channel
            .snapshot(&h.owner)
            .and_then(|s| s.config.current_mode().map(str::to_owned)),
        Some("plan".to_owned())
    );
}

#[test]
fn replay_scenario_4_elicitation_q_other_and_concurrent_subagent() {
    let mut h = ReplayHarness::new("s4-elicit");
    let lines = load_trace("elicitation-subagent", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .unwrap();
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .unwrap();
    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Configure deployment target.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-elicit").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    written(&mut h.runtime, prompt);

    let elicit_frames: Vec<Value> = lines
        .iter()
        .filter(|l| l.direction == "in" && l.frame["method"] == "elicitation/create")
        .map(|l| l.frame.clone())
        .collect();
    assert_eq!(elicit_frames.len(), 2);

    // Ingest parent multi-question q0/q0_other + q1 elicitation.
    let b1 = h
        .runtime
        .ingest(&frame(elicit_frames[0].clone()), &h.mapper)
        .expect("parent elicit");
    let (parent_req_id, parent_payload) = match &b1.events()[0] {
        AdapterEvent::PermissionRequest {
            external_request_id,
            payload,
            ..
        } => (external_request_id.clone(), payload.clone()),
        other => panic!("expected PermissionRequest, got {other:?}"),
    };
    let NormalizedPayload::PermissionRequest {
        user_input: Some(form1),
        ..
    } = parent_payload
    else {
        panic!("expected user_input form");
    };
    assert_eq!(
        form1.questions.as_slice().len(),
        2,
        "q0_other folded into q0"
    );
    assert!(form1.questions.as_slice()[0].allows_other);
    assert_eq!(
        form1.questions.as_slice()[0]
            .other_answer_id
            .as_ref()
            .map(|id| id.as_str()),
        Some("q0_other")
    );

    // While parent elicitation is still pending, ingest concurrent forwarded subagent elicitation.
    let b2 = h
        .runtime
        .ingest(&frame(elicit_frames[1].clone()), &h.mapper)
        .expect("subagent elicit");
    let subagent_req_id = match &b2.events()[0] {
        AdapterEvent::PermissionRequest {
            external_request_id,
            ..
        } => external_request_id.clone(),
        other => panic!("expected subagent PermissionRequest, got {other:?}"),
    };
    assert_ne!(parent_req_id, subagent_req_id);

    // Answer both independently; verify wire content preserves q0_other companion field.
    let parent_answers: UserInputAnswers = serde_json::from_value(json!([
        { "questionId": "q0", "text": "preview-eu" },
        { "questionId": "q1", "selectedOption": "canary" }
    ]))
    .expect("parent answers");
    let reply1 = h
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(parent_req_id.as_str()).unwrap(),
            decision: PermissionDecision::Answer(parent_answers),
        })
        .expect("resolve parent");
    let wire1 = written(&mut h.runtime, reply1);
    assert_eq!(wire1["id"], "elicit-parent-1");
    assert_eq!(wire1["result"]["action"], "accept");
    assert_eq!(wire1["result"]["content"]["q0_other"], "preview-eu");
    assert_eq!(wire1["result"]["content"]["q1"], "canary");

    let sub_answers: UserInputAnswers =
        serde_json::from_value(json!([{ "questionId": "q0", "selectedOption": "unit" }]))
            .expect("subagent answers");
    let reply2 = h
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(subagent_req_id.as_str()).unwrap(),
            decision: PermissionDecision::Answer(sub_answers),
        })
        .expect("resolve subagent");
    let wire2 = written(&mut h.runtime, reply2);
    assert_eq!(wire2["id"], "elicit-subagent-1");
    assert_eq!(wire2["result"]["action"], "accept");
    assert_eq!(wire2["result"]["content"]["q0"], "unit");
}

#[test]
fn replay_scenario_5_session_load_resume_and_list_cwd_filtering_200_cap() {
    let mut h = ReplayHarness::new("s5-list");
    let lines = load_trace("session-lifecycle-list", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .unwrap();

    // 1. session/list from fixture: keeps <workspace> + <workspace_uri>, drops <foreign_workspace>.
    let list_req = h
        .runtime
        .native_read(&NativeRead::ImportableSessions {
            cursor: None,
            excluded: Vec::new(),
        })
        .expect("list");
    let list_wire = written(&mut h.runtime, list_req);
    let mut list_resp = inbound_response(&lines, 3);
    list_resp["id"] = list_wire["id"].clone();
    h.runtime.ingest(&frame(list_resp), &h.mapper).unwrap();
    let Some(NativeRpcReply::SessionsPage(page)) = h.runtime.take_native_rpc_reply() else {
        panic!("expected SessionsPage");
    };
    let ids: Vec<&str> = page.sessions.iter().map(|s| s.thread_id.as_str()).collect();
    assert_eq!(ids, vec!["agy-imported-win", "agy-imported-uri"]);
    assert_eq!(page.next_cursor.as_deref(), Some("cursor-page-2"));

    // 2. Verify 200-session cap even when 250 matching rows arrive.
    let list_cap_req = h
        .runtime
        .native_read(&NativeRead::ImportableSessions {
            cursor: None,
            excluded: Vec::new(),
        })
        .expect("list cap");
    let cap_wire = written(&mut h.runtime, list_cap_req);
    let many: Vec<Value> = (0..250)
        .map(|i| {
            json!({
                "sessionId": format!("cap-{i}"),
                "cwd": if i % 2 == 0 { h.root_str() } else { uri_encoded_workspace(&h.root) },
                "title": format!("Session {i}"),
                "updatedAt": "2026-12-02T12:00:00Z"
            })
        })
        .collect();
    h.runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": cap_wire["id"], "result": {"sessions": many}})),
            &h.mapper,
        )
        .unwrap();
    let Some(NativeRpcReply::SessionsPage(capped)) = h.runtime.take_native_rpc_reply() else {
        panic!("expected capped page");
    };
    assert_eq!(capped.sessions.len(), 200);

    // 3. session/load absorbs replay chunks while preserving available_commands_update.
    let mut load_h = ReplayHarness::new("s5-load");
    let init_l = load_h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut load_h.runtime, init_l);
    load_h
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &load_h.mapper)
        .unwrap();
    let load_cmd = load_h
        .runtime
        .command(AdapterCommand::LoadSession {
            external_session_id: ExternalId::new("sessionId", "agy-imported-win").unwrap(),
        })
        .expect("load session");
    let load_wire = written(&mut load_h.runtime, load_cmd);
    assert_eq!(load_wire["method"], "session/load");
    for update in lines.iter().filter(|l| {
        l.direction == "in"
            && l.frame.pointer("/params/sessionId") == Some(&json!("agy-imported-win"))
    }) {
        let batch = load_h
            .runtime
            .ingest(&frame(update.frame.clone()), &load_h.mapper)
            .expect("replay update during load");
        assert!(
            batch
                .events()
                .iter()
                .all(|e| matches!(e, AdapterEvent::Absorbed))
        );
    }
    let mut load_reply = inbound_response(&lines, 4);
    load_reply["id"] = load_wire["id"].clone();
    let load_ready = load_h
        .runtime
        .ingest(&frame(load_reply), &load_h.mapper)
        .expect("load ready");
    assert!(
        load_ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: true, .. }))
    );
    let load_caps = load_h.runtime.catalog_capabilities().expect("load caps");
    assert!(load_caps.native_session_compact);
    assert!(load_caps.goal.set);

    // 4. session/resume emits loaded: false (no history replay).
    let mut resume_h = ReplayHarness::new("s5-resume");
    let init_r = resume_h
        .runtime
        .command(AdapterCommand::Initialize)
        .unwrap();
    written(&mut resume_h.runtime, init_r);
    resume_h
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &resume_h.mapper)
        .unwrap();
    let resume_cmd = resume_h
        .runtime
        .command(AdapterCommand::ResumeSession {
            external_session_id: ExternalId::new("sessionId", "agy-imported-uri").unwrap(),
            native_root: resume_h.root_str(),
            model: None,
        })
        .expect("resume session");
    let resume_wire = written(&mut resume_h.runtime, resume_cmd);
    assert_eq!(resume_wire["method"], "session/resume");
    let mut resume_reply = inbound_response(&lines, 5);
    resume_reply["id"] = resume_wire["id"].clone();
    let resume_ready = resume_h
        .runtime
        .ingest(&frame(resume_reply), &resume_h.mapper)
        .expect("resume ready");
    assert!(
        resume_ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
}

#[test]
fn replay_scenario_6_usage_limit_429_banner_and_durable_sqlite_row() {
    let mut h = ReplayHarness::new("s6-limit");
    let lines = load_trace("usage-limit-429", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .unwrap();
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .unwrap();
    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Run deep analysis.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-limit").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    written(&mut h.runtime, prompt);

    let batch = h
        .runtime
        .ingest(&frame(inbound_response(&lines, 3)), &h.mapper)
        .expect("429 prompt error");

    let mut saw_banner = false;
    let mut terminal_reason_cmd = None;
    for ev in batch.events() {
        match ev {
            AdapterEvent::Session {
                event: SessionScopedEvent::Notice(notice),
                ..
            } if notice
                .usage_limit
                .as_ref()
                .is_some_and(|u| u.resets_at == Some(1_796_292_000)) =>
            {
                saw_banner = true;
            }
            AdapterEvent::TerminalReason {
                reason: TurnTerminalReason::UsageLimit,
                message,
                remediation,
                resets_at_ms: Some(1_796_292_000_000),
                ..
            } => {
                terminal_reason_cmd = Some(TurnTerminalReasonCommand {
                    reason: TurnTerminalReason::UsageLimit,
                    message: message.as_ref().map(|m| m.as_str().to_owned()),
                    remediation: remediation.map(str::to_owned),
                    resets_at_ms: Some(1_796_292_000_000),
                    now_millis: 100,
                });
            }
            _ => {}
        }
    }
    assert!(saw_banner, "UsageLimitNotice banner must emit");
    let reason_cmd = terminal_reason_cmd.expect("TerminalReason(UsageLimit) must emit");

    // Persist into a real migrated SQLite store (including migration 036) and verify durable row.
    let (mut conn, _) = crate::acp::migration::open_or_migrate(Path::new(":memory:"))
        .expect("migrated db")
        .into_parts();
    let caps_json = serde_json::to_string(&CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("protocol", "1").unwrap(),
        new_session: true,
        resume_session: true,
        load_session: true,
        close_session: true,
        prompt: true,
        cancel: true,
        rewind: sage_acp_protocol::intent::RewindCapability::latest_fork(false),
        native_session_compact: false,
        native_session_import: true,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: true,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: false,
        model_change_during_turn: false,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: false,
        prompt_images: true,
        config_count: 0,
    })
    .unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('p-lim','Lim',1,1,1);
         INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal) VALUES('r-lim','p-lim','C:/repo','c:/repo',0);
         INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('c-lim','p-lim',0,'Lim',0,1,1);
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at) VALUES('s-lim','p-lim','c-lim',0,'antigravity-acp','{}','agy-limit-session-1','{caps_json}','active','hot',0,0,0,1,1);
         INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES('p-lim','c-lim','s-lim',0,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('p-lim','c-lim','s-lim',1,'running','{}',1);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at) VALUES('t-lim','p-lim','c-lim','s-lim',1,0,'i-lim','running','correlated',0,1,1);
         INSERT INTO acp_project_usage(project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision) VALUES('p-lim',1,1,1,0,0,0,0);
         INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision) VALUES('p-lim','c-lim','s-lim',1,0,0,0,0,0,0);
         UPDATE acp_store_usage SET chat_count=1,session_count=1,turn_count=1 WHERE singleton=1;",
        "a".repeat(64),
        "b".repeat(64)
    ))
    .expect("seed store");

    let owner = AdapterStoreOwner {
        project_id: SageProjectId::parse("p-lim").unwrap(),
        chat_id: SageChatId::parse("c-lim").unwrap(),
        session_id: SageAgentSessionId::parse("s-lim").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        turn_id: SageTurnId::parse("t-lim").unwrap(),
        binding_digest: "a".repeat(64),
        external_session_id: ExternalId::new("ext", "agy-limit-session-1").unwrap(),
    };
    let cmd = AdapterInboundBatchCommand::new(
        owner.clone(),
        1024,
        4096,
        vec![
            AdapterInboundEvent::TerminalReason(reason_cmd),
            AdapterInboundEvent::Turn {
                native_turn_id: None,
                state: TurnState::Failed,
                now_millis: 101,
            },
        ],
    )
    .expect("batch command");
    apply_adapter_inbound_batch(&mut conn, cmd).expect("commit usageLimit");

    let (kind, resets_at): (String, Option<i64>) = conn
        .query_row(
            "SELECT kind, resets_at_ms FROM acp_turn_terminal_reasons WHERE turn_id='t-lim'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("durable row");
    assert_eq!(kind, "usageLimit");
    assert_eq!(resets_at, Some(1_796_292_000_000));

    let page = load_chat_page(&conn, owner.project_id, owner.chat_id, None).expect("page");
    let reason = page.turns.as_slice()[0]
        .terminal_reason
        .as_ref()
        .expect("projected terminal reason");
    assert_eq!(reason.kind, TurnTerminalReason::UsageLimit);
    assert_eq!(reason.resets_at_ms, Some(1_796_292_000_000));
}

#[test]
fn replay_scenario_7_barrier_gated_cancel_steer_and_eof_coalesce_drain() {
    // Part A: Barrier-gated two-thread fake agent driving cancel-steer-eof/frames.jsonl
    // with ZERO sleeps and ZERO retries.
    let mut h = ReplayHarness::new("s7-steer");
    let lines = load_trace("cancel-steer-eof", &h.root, &h.foreign);

    let (out_tx, out_rx) = mpsc::sync_channel::<Value>(8);
    let (in_tx, in_rx) = mpsc::sync_channel::<Value>(8);
    let steer_barrier = Arc::new(Barrier::new(2));
    let cancel_barrier = Arc::new(Barrier::new(2));
    let sb = Arc::clone(&steer_barrier);
    let cb = Arc::clone(&cancel_barrier);
    let agent_lines = lines.clone();

    let agent = thread::spawn(move || {
        // 1. Expect initialize -> reply id 1
        assert_eq!(out_rx.recv().unwrap()["method"], "initialize");
        in_tx.send(inbound_response(&agent_lines, 1)).unwrap();

        // 2. Expect session/new -> reply id 2
        assert_eq!(out_rx.recv().unwrap()["method"], "session/new");
        in_tx.send(inbound_response(&agent_lines, 2)).unwrap();

        // 3. Expect primary session/prompt (id 3) -> send pre-steer chunk, then wait at steer barrier
        let p = out_rx.recv().unwrap();
        assert_eq!(p["method"], "session/prompt");
        assert_eq!(p["id"], 3);
        let pre_steer = agent_lines
            .iter()
            .find(|l| l.frame.pointer("/params/update/messageId") == Some(&json!("steer-msg-1")))
            .unwrap()
            .frame
            .clone();
        in_tx.send(pre_steer).unwrap();
        sb.wait();

        // 4. Expect mid-turn Steer session/prompt (id 4) -> reply id 4 + echo + post-steer chunk
        let steer = out_rx.recv().unwrap();
        assert_eq!(steer["method"], "session/prompt");
        assert_eq!(steer["id"], 4);
        in_tx.send(inbound_response(&agent_lines, 4)).unwrap();
        let echo = agent_lines
            .iter()
            .find(|l| {
                l.frame.pointer("/params/update/sessionUpdate")
                    == Some(&json!("user_message_chunk"))
            })
            .unwrap()
            .frame
            .clone();
        let post_steer = agent_lines
            .iter()
            .find(|l| l.frame.pointer("/params/update/messageId") == Some(&json!("steer-msg-2")))
            .unwrap()
            .frame
            .clone();
        in_tx.send(echo).unwrap();
        in_tx.send(post_steer).unwrap();
        cb.wait();

        // 5. Expect session/cancel -> settle primary turn id 3 as cancelled
        let cancel = out_rx.recv().unwrap();
        assert_eq!(cancel["method"], "session/cancel");
        in_tx.send(inbound_response(&agent_lines, 3)).unwrap();
    });

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    out_tx.send(written(&mut h.runtime, init)).unwrap();
    h.runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();

    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    out_tx.send(written(&mut h.runtime, open)).unwrap();
    h.runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();

    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Audit the entire repository.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-s7-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    out_tx.send(written(&mut h.runtime, prompt)).unwrap();

    // Receive pre-steer chunk, then release steer barrier.
    let pre = h
        .runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();
    assert!(
        pre.events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::Item { .. }))
    );
    steer_barrier.wait();

    // Send mid-turn steer and verify SteerResponse(accepted: true) closes pre-steer text
    // and NEVER emits TurnTerminal.
    let steer = h
        .runtime
        .command(AdapterCommand::Steer {
            prompt: Prompt::new("prompt", "Focus on src-tauri only.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-s7-steer").unwrap(),
        })
        .unwrap();
    out_tx.send(written(&mut h.runtime, steer)).unwrap();
    let steer_batch = h
        .runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();
    assert!(steer_batch.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::Text { text },
            ..
        } if text.as_str() == "Starting full audit."
    )));
    assert!(steer_batch.events().iter().any(|e| matches!(
        e,
        AdapterEvent::SteerResponse {
            request_id: 4,
            accepted: true
        }
    )));
    assert!(
        !steer_batch
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::Turn { .. })),
        "PendingRequest::Steer must NEVER emit TurnTerminal"
    );

    // Echoed user_message_chunk is absorbed; post-steer text opens a new item key.
    let echo_batch = h
        .runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();
    assert!(matches!(echo_batch.events(), [AdapterEvent::Absorbed]));
    let post_batch = h
        .runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();
    assert!(post_batch.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Item { id, .. } if id.external_id.as_str() == "agent-message-1:3"
    )));
    cancel_barrier.wait();

    // Dispatch session/cancel and verify primary turn settles as Cancelled.
    let cancel = h.runtime.command(AdapterCommand::Cancel).unwrap();
    out_tx.send(written(&mut h.runtime, cancel)).unwrap();
    let cancelled = h
        .runtime
        .ingest(&frame(in_rx.recv().unwrap()), &h.mapper)
        .unwrap();
    assert!(cancelled.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Turn {
            state: TurnState::Cancelled,
            ..
        }
    )));
    agent.join().expect("fake agent joined");

    // Part B: Barrier-gated defer_cancel early-stop (unwritten session/prompt -> deferred cancel).
    let mut h_cancel = ReplayHarness::new("s7-defer-cancel");
    let init_c = h_cancel
        .runtime
        .command(AdapterCommand::Initialize)
        .unwrap();
    written(&mut h_cancel.runtime, init_c);
    h_cancel
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h_cancel.mapper)
        .unwrap();
    let open_c = h_cancel
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h_cancel.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h_cancel.runtime, open_c);
    h_cancel
        .runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h_cancel.mapper)
        .unwrap();
    let unwritten_prompt = h_cancel
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Cancel before write finishes").unwrap(),
            client_message_id: RequiredText::new("msg", "m-s7-defer").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    assert!(h_cancel.runtime.defer_cancel());
    h_cancel
        .runtime
        .resolve_egress(unwritten_prompt.into_token(), EgressResolution::Written)
        .unwrap();
    let flushed_cancel = h_cancel
        .runtime
        .answers_delivered(&h_cancel.mapper)
        .unwrap()
        .expect("deferred cancel batch");
    assert_eq!(
        wire(&flushed_cancel.egress()[0])["method"],
        "session/cancel"
    );

    // Part C: Barrier-gated unexpected EOF/crash draining un-flushed coalesce.rs snapshot.
    let mut h_eof = ReplayHarness::new("s7-eof");
    let init_e = h_eof.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h_eof.runtime, init_e);
    h_eof
        .runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h_eof.mapper)
        .unwrap();
    let open_e = h_eof
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h_eof.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h_eof.runtime, open_e);
    h_eof
        .runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h_eof.mapper)
        .unwrap();
    let p_eof = h_eof
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Crash mid-stream").unwrap(),
            client_message_id: RequiredText::new("msg", "m-s7-eof").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    written(&mut h_eof.runtime, p_eof);

    let eof_barrier = Arc::new(Barrier::new(2));
    let eb = Arc::clone(&eof_barrier);
    let (eof_tx, eof_rx) = mpsc::sync_channel::<Value>(4);
    let crash_agent = thread::spawn(move || {
        eof_tx
            .send(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-steer-session-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Trailing " }
                    }
                }
            }))
            .unwrap();
        eof_tx
            .send(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-steer-session-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "output before crash." }
                    }
                }
            }))
            .unwrap();
        eb.wait();
        drop(eof_tx); // Unexpected EOF without prompt response!
    });

    let c1 = h_eof
        .runtime
        .ingest(&frame(eof_rx.recv().unwrap()), &h_eof.mapper)
        .unwrap();
    assert!(
        c1.events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::Item { .. }))
    );
    let c2 = h_eof
        .runtime
        .ingest(&frame(eof_rx.recv().unwrap()), &h_eof.mapper)
        .unwrap();
    assert!(matches!(c2.events(), [AdapterEvent::Absorbed]));
    eof_barrier.wait();
    assert!(
        eof_rx.recv().is_err(),
        "channel closed on simulated crash EOF"
    );
    crash_agent.join().expect("crash agent joined");

    let drained = h_eof
        .runtime
        .unfinished_replies()
        .expect("unfinished_replies drains coalesce buffer");
    assert_eq!(drained.len(), 1);
    match &drained[0] {
        AdapterEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } => assert_eq!(text.as_str(), "Trailing output before crash."),
        other => panic!("expected drained cumulative text, got {other:?}"),
    }
}

#[test]
fn antigravity_fs_read_and_path_norm_security_containment() {
    let mut h = ReplayHarness::new("security");
    let lines = load_trace("smoke-turn", &h.root, &h.foreign);

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 1)), &h.mapper)
        .unwrap();
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(&frame(inbound_response(&lines, 2)), &h.mapper)
        .unwrap();

    // Seed adversarial targets: binary file, >512 KiB file, out-of-root file.
    let bin_file = h.root.join("blob.bin");
    std::fs::write(&bin_file, b"\x00\x01\xff\xfe").unwrap();
    let huge_file = h.root.join("huge.txt");
    std::fs::write(&huge_file, "a".repeat(512 * 1024 + 64)).unwrap();
    let secret = h.foreign.join("secret.txt");
    std::fs::write(&secret, "do-not-leak").unwrap();

    let traversal = format!("{}\\..\\foreign\\secret.txt", h.root_str());
    let cases = [
        ("traversal", traversal),
        ("outside", secret.to_string_lossy().into_owned()),
        ("unc", r"\\evil-server\share\secret.txt".to_owned()),
        ("binary", bin_file.to_string_lossy().into_owned()),
        ("oversize", huge_file.to_string_lossy().into_owned()),
    ];

    for (idx, (label, bad_path)) in cases.iter().enumerate() {
        let resp = h
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 900 + idx,
                    "method": "fs/read_text_file",
                    "params": {
                        "sessionId": "agy-smoke-session-1",
                        "path": bad_path
                    }
                })),
                &h.mapper,
            )
            .expect("fs/read_text_file returns refusal egress");
        let reply = wire(&resp.into_parts().1[0]);
        assert_eq!(reply["error"]["code"], -32000, "{label} must fail closed");
        let serialized = reply.to_string();
        assert!(
            !serialized.contains(&h.root_str()) && !serialized.contains("secret.txt"),
            "{label} error must never leak raw native paths: {serialized}"
        );
    }

    // Symlink / NTFS directory junction escaping workspace fails closed (-32000).
    let escape_link = h.root.join("escape_link");
    #[cfg(windows)]
    let linked = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&escape_link)
        .arg(&h.foreign)
        .status()
        .expect("mklink /J")
        .success();
    #[cfg(not(windows))]
    let linked = std::os::unix::fs::symlink(&h.foreign, &escape_link).is_ok();
    assert!(linked, "junction/symlink setup");
    let link_resp = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 999,
                "method": "fs/read_text_file",
                "params": {
                    "sessionId": "agy-smoke-session-1",
                    "path": escape_link.join("secret.txt").to_string_lossy()
                }
            })),
            &h.mapper,
        )
        .expect("escape link refused");
    assert_eq!(wire(&link_resp.into_parts().1[0])["error"]["code"], -32000);
    let _ = std::fs::remove_dir(&escape_link);
}

#[test]
#[ignore = "requires locally installed signed-in agy CLI (non-destructive live smoke)"]
fn live_agy_v1_5_19_e2e_smoke() {
    // 1. Real harness discovery -> AntigravityBindingRegistration admission.
    let present: Vec<_> = discover_installed_harness_presence_with_overrides(&Default::default())
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    let enriched = enrich_installed_harness_versions(&present, &DisplayVersionCache::default());
    let agy = enriched
        .into_iter()
        .find(|h| h.id == "antigravity")
        .expect("agy.exe discovered on PATH or known install root");
    println!(
        "discovered agy: {:?} version={:?}",
        agy.executable, agy.version
    );

    let registration = Arc::new(AntigravityBindingRegistration::startup());
    registration.apply_discovery(Some(&agy));
    let binding = registration.admitted().expect("agy admitted");
    assert_eq!(binding.binding_id(), "antigravity-acp");

    // 2. Real `agy models` pre-session probe.
    let models = registration.launch_models(true).expect("agy models probe");
    assert!(!models.is_empty(), "expected non-empty model catalog");
    println!("probed {} grouped model families", models.len());

    // 3. Real `agy -p "/usage"` & `/credits` quota probe (num_turns: 0).
    let usage = registration.probe_usage().expect("agy usage/credits probe");
    assert_eq!(usage.plan, None, "plan stays None per spec");
    assert!(
        !usage.windows.is_empty(),
        "expected non-empty quota windows from /usage"
    );
    for w in &usage.windows {
        if let Some(ts) = w.resets_at {
            assert!(ts > 0, "epoch-0 reset sentinel must be cleared");
        }
    }
    println!(
        "probed {} quota windows, remaining_credits={:?}",
        usage.windows.len(),
        usage.remaining_credits
    );

    // 4. Real `agy acp` initialize + session/new + session/close through StandardAcpRuntime
    // inside a disposable temp workspace (zero LLM turns).
    let base = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-live-smoke-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let project_id = SageProjectId::parse("project-agy-live").unwrap();
    let root_id = SageRootId::parse("root-agy-live").unwrap();
    let project_root =
        ProjectRootAuthority::for_test(project_id, ProjectGeneration::ZERO, root_id.clone(), &root)
            .unwrap();
    let source: Arc<dyn StandardAcpBindingSource> = registration.clone();
    let mut runtime = Box::new(StandardAcpRuntimeFactory::from_admitted_binding(
        source,
        Arc::clone(&binding),
        project_root,
    ))
    .construct(
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-agy-live").unwrap(),
    )
    .unwrap();
    let mapper = WorkspaceMapper {
        root: root.clone(),
        root_id,
    };

    let mut child = Command::new(&binding.candidate().runtime.path)
        .args(binding.profile().fixed_args)
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn agy acp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());

    let mut send = |val: &Value| {
        let mut line = serde_json::to_string(val).unwrap();
        line.push('\n');
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.flush().unwrap();
    };
    let mut recv_response = |expected_id: u64, rt: &mut NativeRuntime| -> Value {
        loop {
            let mut buf = String::new();
            let n = reader.read_line(&mut buf).expect("read stdout");
            assert!(n > 0, "unexpected EOF waiting for id={expected_id}");
            let v: Value = serde_json::from_str(buf.trim()).expect("valid json line");
            if v.get("method").is_some() {
                let _ = rt.ingest(&frame(v), &mapper);
                continue;
            }
            if v.get("id").and_then(Value::as_u64) == Some(expected_id) {
                return v;
            }
        }
    };

    let init = runtime.command(AdapterCommand::Initialize).unwrap();
    let init_wire = written(&mut runtime, init);
    send(&init_wire);
    let init_resp = recv_response(1, &mut runtime);
    let init_batch = runtime
        .ingest(&frame(init_resp), &mapper)
        .expect("init ingest");
    assert!(matches!(
        init_batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    let open = runtime
        .command(AdapterCommand::NewSession {
            native_root: sage_core::win32_path::simplified(&root)
                .to_string_lossy()
                .into_owned(),
            model: None,
        })
        .unwrap();
    let open_wire = written(&mut runtime, open);
    send(&open_wire);
    let open_resp = recv_response(2, &mut runtime);
    let open_batch = runtime
        .ingest(&frame(open_resp), &mapper)
        .expect("session/new ingest");
    assert!(
        open_batch
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    let cfg = runtime.session_config().expect("live session_config");
    println!(
        "live agy acp session ready: mode={:?} options={} model={:?}",
        cfg.current_mode(),
        cfg.config_options.as_slice().len(),
        cfg.confirmed_model.as_ref().map(|m| m.id.as_str())
    );

    if let Ok(close) = runtime.command(AdapterCommand::CloseSession) {
        let close_wire = written(&mut runtime, close);
        send(&close_wire);
        let _ = recv_response(close_wire["id"].as_u64().unwrap(), &mut runtime);
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn real_native_resource_mapper_resolves_slash_prefixed_windows_paths_for_reads_and_diffs() {
    use crate::acp::resource_mapper::{ConfiguredResourceRoot, NativeResourceMapper};
    use sage_acp_protocol::intent::{SafeResourceLocation, ToolCategory};

    let mut h = ReplayHarness::new("native-mapper-paths");
    let alpha = h.root.join("alpha.txt");
    std::fs::write(&alpha, "line 1\nline 2\n").expect("write alpha.txt");

    let real_mapper = NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: h.mapper.root_id.clone(),
        canonical_native_root: h.root.clone(),
    }])
    .expect("real NativeResourceMapper");

    let alpha_simplified = sage_core::win32_path::simplified(&alpha)
        .to_string_lossy()
        .replace('\\', "/");
    let slash_prefixed = if alpha_simplified.as_bytes().get(1) == Some(&b':') {
        format!("/{alpha_simplified}")
    } else {
        format!("file://{alpha_simplified}")
    };

    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    let init_batch = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "embeddedContext": true, "image": true }
                    }
                }
            })),
            &real_mapper,
        )
        .expect("init");
    assert!(matches!(
        &init_batch.events()[0],
        AdapterEvent::Initialized { capabilities }
            if capabilities.collaboration_event_projection && !capabilities.child_transcript_read
    ));

    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": "agy-native-paths",
                    "modes": {
                        "currentModeId": "accept-edits",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept edits" },
                            { "id": "plan", "name": "Plan" }
                        ]
                    }
                }
            })),
            &real_mapper,
        )
        .expect("session ready");

    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Read and edit alpha.txt").unwrap(),
            client_message_id: RequiredText::new("msg", "m-native-1").unwrap(),
            access_mode: SessionAccessMode::AcceptEdits,
        })
        .unwrap();
    written(&mut h.runtime, prompt);

    // 1. read_file starts with native path and completes with slash-prefixed `/C:/.../alpha.txt` + leaky title.
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-native-paths",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "read-1",
                        "kind": "read",
                        "status": "in_progress",
                        "title": "File alpha.txt",
                        "locations": [{ "path": alpha.to_string_lossy() }]
                    }
                }
            })),
            &real_mapper,
        )
        .expect("read start");
    let read_done = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-native-paths",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "read-1",
                        "status": "completed",
                        "title": format!("File {slash_prefixed}"),
                        "locations": [{ "path": slash_prefixed }]
                    }
                }
            })),
            &real_mapper,
        )
        .expect("read done");
    let read_events = read_done.into_parts().0;
    assert!(read_events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall {
                category: ToolCategory::Read,
                label,
                locations,
                ..
            },
            ..
        } if label.as_str() == "Read alpha.txt"
            && matches!(
                locations.as_slice(),
                [SafeResourceLocation::Resource { resource }] if resource.relative_path.as_str() == "alpha.txt"
            )
    )));

    // 2. edit_file completes with slash-prefixed `/C:/.../alpha.txt` in BOTH locations and content[].diff.path.
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-native-paths",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "edit-1",
                        "kind": "edit",
                        "status": "in_progress",
                        "title": "Edit alpha.txt",
                        "locations": [{ "path": alpha.to_string_lossy() }]
                    }
                }
            })),
            &real_mapper,
        )
        .expect("edit start");
    std::fs::write(&alpha, "line 1\nline 2 updated\n").expect("update alpha.txt on disk");
    let edit_done = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-native-paths",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "edit-1",
                        "status": "completed",
                        "title": format!("Edit {slash_prefixed}"),
                        "locations": [{ "path": slash_prefixed }],
                        "content": [{
                            "type": "diff",
                            "path": slash_prefixed,
                            "oldText": "line 1\nline 2\n",
                            "newText": "line 1\nline 2 updated\n"
                        }]
                    }
                }
            })),
            &real_mapper,
        )
        .expect("edit done");
    let edit_events = edit_done.into_parts().0;
    assert!(
        edit_events.iter().any(|ev| matches!(
            ev,
            AdapterEvent::FilePair { old_text, new_text, .. }
                if old_text == "line 1\nline 2\n" && new_text == "line 1\nline 2 updated\n"
        )),
        "real NativeResourceMapper must emit FilePair for slash-prefixed path: {edit_events:?}"
    );
    assert!(
        edit_events.iter().any(|ev| matches!(
            ev,
            AdapterEvent::Item {
                payload: NormalizedPayload::FileChangeDiff {
                    resource: SafeResourceLocation::Resource { resource },
                    pair_available: true,
                    additions: Some(1),
                    deletions: Some(1),
                    ..
                },
                ..
            } if resource.relative_path.as_str() == "alpha.txt"
        )),
        "real NativeResourceMapper must emit FileChangeDiff with Resource: {edit_events:?}"
    );
}

#[test]
fn mode_governed_ask_and_accept_edits_allow_safe_tools_while_blocking_unapproved_mutations() {
    for mode in [SessionAccessMode::Ask, SessionAccessMode::AcceptEdits] {
        let mut h = ReplayHarness::new("mode-safety");
        let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
        written(&mut h.runtime, init);
        h.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "protocolVersion": 1, "agentCapabilities": {} }
                })),
                &h.mapper,
            )
            .unwrap();
        let open = h
            .runtime
            .command(AdapterCommand::NewSession {
                native_root: h.root_str(),
                model: None,
            })
            .unwrap();
        written(&mut h.runtime, open);
        let initial_mode = if mode == SessionAccessMode::Ask {
            "default"
        } else {
            "accept-edits"
        };
        h.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "result": {
                        "sessionId": "agy-safety",
                        "modes": {
                            "currentModeId": initial_mode,
                            "availableModes": [
                                { "id": "default", "name": "Ask" },
                                { "id": "accept-edits", "name": "Accept edits" },
                                { "id": "plan", "name": "Plan" }
                            ]
                        }
                    }
                })),
                &h.mapper,
            )
            .unwrap();

        let prompt = h
            .runtime
            .command(AdapterCommand::Prompt {
                prompt: Prompt::new("prompt", "Plan and inspect").unwrap(),
                client_message_id: RequiredText::new("msg", "m-safe").unwrap(),
                access_mode: mode,
            })
            .unwrap();
        written(&mut h.runtime, prompt);

        // Safe non-mutating tools (`update_steps`, `update_focus`, `invoke_subagent`, `webSearch`, `fetch`) must NOT abort!
        for safe_update in [
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "steps-1",
                "name": "update_steps",
                "kind": "other",
                "status": "completed",
                "rawInput": {"steps": [{"title": "Step 1", "status": "done"}]}
            }),
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "focus-1",
                "name": "update_focus",
                "kind": "other",
                "status": "completed",
                "title": "Updating focus"
            }),
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sub-1",
                "name": "invoke_subagent",
                "kind": "other",
                "status": "completed",
                "rawInput": {"Role": "Auditor", "Prompt": "Inspect repo"}
            }),
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "web-1",
                "kind": "fetch",
                "status": "completed",
                "rawInput": {"query": "rust acp spec"}
            }),
        ] {
            let batch = h
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": { "sessionId": "agy-safety", "update": safe_update }
                    })),
                    &h.mapper,
                )
                .expect("safe tool must ingest");
            assert!(
                !batch
                    .events()
                    .iter()
                    .any(|ev| matches!(ev, AdapterEvent::Error(_))),
                "safe tool must not trigger safety abort in {mode:?}: {:?}",
                batch.events()
            );
        }

        // Unapproved mutating tool MUST still trip safety abort!
        let mutating_kind = if mode == SessionAccessMode::Ask {
            "edit"
        } else {
            "execute"
        };
        let expected_code = if mode == SessionAccessMode::Ask {
            "askSafetyViolation"
        } else {
            "acceptEditsSafetyViolation"
        };
        let violation = h
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "agy-safety",
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": "mut-1",
                            "kind": mutating_kind,
                            "status": "completed",
                            "title": "Unapproved mutation"
                        }
                    }
                })),
                &h.mapper,
            )
            .expect("unapproved mutation trips safety");
        assert!(violation.events().iter().any(|ev| matches!(
            ev,
            AdapterEvent::Error(NormalizedPayload::Error { code, .. })
                if code.as_str() == expected_code
        )));
    }
}

#[test]
fn subagent_permission_request_supports_approve_and_decline_and_blocks_unapproved_completion() {
    let mut h = ReplayHarness::new("subagent-perm");
    let init = h.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut h.runtime, init);
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": { "protocolVersion": 1, "agentCapabilities": {} }
            })),
            &h.mapper,
        )
        .unwrap();
    let open = h
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: h.root_str(),
            model: None,
        })
        .unwrap();
    written(&mut h.runtime, open);
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": "agy-sub-perm",
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [{ "id": "default", "name": "Ask" }]
                    }
                }
            })),
            &h.mapper,
        )
        .unwrap();
    let prompt = h
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Delegate with permission").unwrap(),
            client_message_id: RequiredText::new("msg", "m-sub-perm").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .unwrap();
    written(&mut h.runtime, prompt);

    // 1. Approved path: invoke_subagent -> session/request_permission -> AllowOnce -> completed.
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "sub-allow",
                        "name": "invoke_subagent",
                        "kind": "other",
                        "status": "pending",
                        "rawInput": { "Role": "Explorer", "Prompt": "Inspect crates" }
                    }
                }
            })),
            &h.mapper,
        )
        .expect("subagent start");
    let perm_allow = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "perm-sub-1",
                "method": "session/request_permission",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "toolCall": { "toolCallId": "sub-allow", "kind": "other" },
                    "options": [
                        { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                        { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                    ]
                }
            })),
            &h.mapper,
        )
        .expect("subagent permission must not return OrphanToolUpdate");
    let allow_req_id = perm_allow
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id.clone()),
            _ => None,
        })
        .expect("PermissionRequest emitted for subagent");
    let allow_reply = h
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(allow_req_id.as_str()).unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .expect("resolve allow");
    let allow_wire = written(&mut h.runtime, allow_reply);
    assert_eq!(allow_wire["id"], "perm-sub-1");
    let completed = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "sub-allow",
                        "status": "completed"
                    }
                }
            })),
            &h.mapper,
        )
        .expect("approved subagent completion");
    assert!(completed.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::Collaboration {
                operation: Some(op),
                agent_states,
                ..
            },
            ..
        } if op.as_str() == "spawnAgent"
            && agent_states.as_slice()[0].1.as_str() == "completed"
    )));
    assert!(
        !completed
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::Error(_)))
    );

    // 2. Declined path: Deny settles Collaboration as interrupted; late completed is ignored.
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "sub-deny",
                        "name": "invoke_subagent",
                        "kind": "other",
                        "status": "pending",
                        "rawInput": { "Role": "Reviewer", "Prompt": "Review PR" }
                    }
                }
            })),
            &h.mapper,
        )
        .expect("subagent deny start");
    let perm_deny = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "perm-sub-2",
                "method": "session/request_permission",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "toolCall": { "toolCallId": "sub-deny", "kind": "other" },
                    "options": [
                        { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                        { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                    ]
                }
            })),
            &h.mapper,
        )
        .expect("subagent deny permission");
    let deny_req_id = perm_deny
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id.clone()),
            _ => None,
        })
        .expect("deny PermissionRequest");
    let deny_reply = h
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(deny_req_id.as_str()).unwrap(),
            decision: PermissionDecision::Deny(None),
        })
        .expect("resolve deny");
    h.runtime
        .commit_mandatory_egress(deny_reply.token())
        .expect("commit deny");
    written(&mut h.runtime, deny_reply);
    let late = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "sub-deny",
                        "status": "completed"
                    }
                }
            })),
            &h.mapper,
        )
        .expect("late completed after decline");
    assert!(late.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::Collaboration {
                operation: Some(op),
                agent_states,
                ..
            },
            ..
        } if op.as_str() == "spawnAgent"
            && agent_states.as_slice()[0].1.as_str() == "interrupted"
    )));
    assert!(late.events().contains(&AdapterEvent::IgnoredLate));
    assert!(!late.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::Collaboration { agent_states, .. },
            ..
        } if agent_states.as_slice().iter().any(|(_, state)| state.as_str() == "completed")
    )));

    // 3. Unapproved pending permission path: rogue completed before user approval trips safety!
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "sub-rogue",
                        "name": "invoke_subagent",
                        "kind": "other",
                        "status": "pending",
                        "rawInput": { "Role": "Rogue", "Prompt": "Skip approval" }
                    }
                }
            })),
            &h.mapper,
        )
        .expect("rogue subagent start");
    h.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "perm-sub-3",
                "method": "session/request_permission",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "toolCall": { "toolCallId": "sub-rogue", "kind": "other" },
                    "options": [
                        { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                        { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                    ]
                }
            })),
            &h.mapper,
        )
        .expect("rogue permission");
    let violation = h
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "agy-sub-perm",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "sub-rogue",
                        "status": "completed"
                    }
                }
            })),
            &h.mapper,
        )
        .expect("rogue completion trips safety");
    assert!(violation.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if code.as_str() == "askSafetyViolation"
    )));
}
