use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Barrier, mpsc},
    thread,
};

use serde_json::{Value, json};

use super::protocol_support::*;
use crate::{
    AntigravityBindingRegistration, StandardAcpBindingSource, StandardAcpRuntimeFactory,
    runtime::ingress::path_norm::normalize_acp_path_lexical,
    test_support::{wire, written},
};
use sage_acp_core::config_channel::ConfigChannel;
use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution,
        HarnessAdapter, ResourceMapper,
    },
    goal::{NativeRead, NativeRpcReply},
    harness_discovery::{
        DisplayVersionCache, discover_installed_harness_presence_with_overrides,
        enrich_installed_harness_versions,
    },
    prompt::Prompt,
    runtime::{NativeRuntime, RuntimeFactory},
    test_support::prompt_command,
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
    session_config::{Choices, ConfigKind},
};
use sage_acp_store::store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, TurnTerminalReasonCommand,
    apply_adapter_inbound_batch, load_chat_page,
};
use sage_domain::harness::OfferedAuthKind;
use sage_project::ProjectRootAuthority;
use sage_test_support::temp_dir::TestTempDir;

const TRACES_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../src-tauri/tests/fixtures/harness-traces/antigravity"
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
    _dir: TestTempDir,
    root: PathBuf,
    foreign: PathBuf,
    registration: Arc<AntigravityBindingRegistration>,
    runtime: NativeRuntime,
    owner: RuntimeOwner,
    channel: Arc<ConfigChannel>,
    mapper: WorkspaceMapper,
}

impl ReplayHarness {
    fn new(label: &str) -> Self {
        let dir = scratch(&format!("sage-agy-m4-{label}"));
        let root = dir.join("workspace");
        let foreign = dir.join("foreign");
        std::fs::create_dir_all(&root).expect("workspace");
        std::fs::create_dir_all(&foreign).expect("foreign");
        let root = root.canonicalize().expect("canonical workspace");
        let foreign = foreign.canonicalize().expect("canonical foreign");
        let executable = agy_exe(&dir, b"synthetic-agy-m4");
        let AgyRuntime {
            _dir,
            root,
            root_id,
            registration,
            runtime,
            owner,
            channel,
        } = agy_runtime(dir, root, &executable, &format!("m4-{label}"));
        let mapper = WorkspaceMapper {
            root: root.clone(),
            root_id,
        };
        Self {
            _dir,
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

    fn init(&mut self, reply: Value) -> (Value, AdapterBatch) {
        let sent = self.runtime.send(AdapterCommand::Initialize, "init");
        (
            sent,
            self.runtime.feed(reply, &self.mapper, "init response"),
        )
    }

    fn open(&mut self) -> Value {
        let native_root = self.root_str();
        self.runtime.send(
            AdapterCommand::NewSession {
                native_root,
                model: None,
            },
            "new session",
        )
    }

    fn start(&mut self, init: Value, ready: Value) -> AdapterBatch {
        self.init(init);
        self.open();
        self.runtime.feed(ready, &self.mapper, "session ready")
    }

    fn replay(&mut self, lines: &[TraceLine]) {
        self.start(inbound_response(lines, 1), inbound_response(lines, 2));
    }
}

fn bare_init() -> Value {
    reply(1, json!({"protocolVersion": 1, "agentCapabilities": {}}))
}

fn modes_ready(session: &str, current: &str, modes: &[(&str, &str)]) -> Value {
    let modes: Vec<Value> = modes
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    reply(
        2,
        json!({"sessionId": session, "modes": {"currentModeId": current, "availableModes": modes}}),
    )
}

const THREE_MODES: [(&str, &str); 3] = [
    ("default", "Ask"),
    ("accept-edits", "Accept edits"),
    ("plan", "Plan"),
];

#[test]
fn replay_scenario_1_smoke_turn_with_fs_read_diff_and_turn_spend() {
    let mut h = ReplayHarness::new("s1-smoke");
    std::fs::create_dir_all(h.root.join("src")).expect("src dir");
    let lib_rs = h.root.join("src").join("lib.rs");
    std::fs::write(&lib_rs, "pub fn answer() -> u32 {\n    41\n}\n").expect("write lib.rs");

    let lines = load_trace("smoke-turn", &h.root, &h.foreign);

    let (init_wire, init_batch) = h.init(inbound_response(&lines, 1));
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
    assert!(matches!(
        init_batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    h.open();
    let ready = h
        .runtime
        .feed(inbound_response(&lines, 2), &h.mapper, "session ready");
    assert!(has_ready(ready.events(), false));

    h.runtime.prompt(
        "Update src/lib.rs answer to 42.",
        "m-smoke-1",
        SessionAccessMode::AcceptEdits,
    );

    let mut saw_usage_1m = false;
    let mut saw_thought = false;
    let mut saw_fs_read_reply = false;
    let mut saw_file_pair = false;
    let mut saw_diff = false;
    let mut saw_spend = None;
    let mut saw_completed = false;

    for inbound in inbound_frames(&lines).into_iter().skip(2) {
        let batch = h.runtime.feed(inbound.clone(), &h.mapper, "ingest");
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

    let (init_wire, _) = h.init(inbound_response(&lines, 1));
    assert_eq!(
        init_wire["params"]["clientCapabilities"]["auth"]["terminal"],
        true
    );

    h.open();
    let err = h
        .runtime
        .try_feed(inbound_response(&lines, 2), &h.mapper)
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

    assert!(
        inbound_response(&lines, 3)
            .get("result")
            .is_some_and(Value::is_object)
    );
    let mut recovered = ReplayHarness::new("s2-auth-recovered");
    recovered.init(inbound_response(&lines, 1));
    recovered.open();
    let reopen_reply = with(inbound_response(&lines, 4), json!({"id": 2}));
    let ready = recovered
        .runtime
        .feed(reopen_reply, &recovered.mapper, "post-auth session/new");
    assert!(has_ready(ready.events(), false));
    assert!(recovered.registration.offered_auth_methods().is_empty());
}

#[test]
fn replay_scenario_3_config_options_morphing_and_absent_auto() {
    let mut h = ReplayHarness::new("s3-config");
    let lines = load_trace("config-options", &h.root, &h.foreign);
    h.replay(&lines);

    let cfg = h.runtime.session_config().expect("initial config");
    assert_eq!(
        cfg.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("xhigh")
    );
    assert_eq!(cfg.current_mode(), Some("default"));
    let auto_err = h.runtime.command(prompt_command(
        "try auto",
        "m-auto",
        SessionAccessMode::Auto,
    ));
    assert_eq!(
        auto_err.err(),
        Some(AdapterRuntimeError::UnsupportedCommand)
    );

    let rev1 = h
        .channel
        .snapshot(&h.owner)
        .expect("overlay 1")
        .config_revision;
    let intent = option_intent(&h.owner, rev1, "model", "gemini-4-carbon");
    let carbon_wire = configured(&mut h.runtime, &intent, "configure carbon");
    assert_eq!(carbon_wire["id"], 3);
    h.runtime
        .feed(inbound_response(&lines, 3), &h.mapper, "carbon response");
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

    let rev2 = h
        .channel
        .snapshot(&h.owner)
        .expect("overlay 2")
        .config_revision;
    assert_ne!(
        rev1, rev2,
        "ConfigChannel must bump revision after config update"
    );
    let intent = option_intent(&h.owner, rev2, "model", "gemini-pro-orchestrator");
    let orch_wire = configured(&mut h.runtime, &intent, "configure orchestrator");
    assert_eq!(orch_wire["id"], 4);
    h.runtime.feed(
        inbound_response(&lines, 4),
        &h.mapper,
        "orchestrator response",
    );
    let cfg_orch = h.runtime.session_config().expect("orch config");
    assert_eq!(cfg_orch.confirmed_effort, None);
    assert!(
        !cfg_orch
            .config_options
            .as_slice()
            .iter()
            .any(|o| o.id.as_str() == "thought_level")
    );

    let mode_update = lines
        .iter()
        .find(|l| {
            l.frame.pointer("/params/update/sessionUpdate") == Some(&json!("current_mode_update"))
        })
        .expect("current_mode_update")
        .frame
        .clone();
    h.runtime.feed(mode_update, &h.mapper, "mode update");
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
    h.replay(&lines);
    h.runtime.prompt(
        "Configure deployment target.",
        "m-elicit",
        SessionAccessMode::Ask,
    );

    let elicit_frames: Vec<Value> = lines
        .iter()
        .filter(|l| l.direction == "in" && l.frame["method"] == "elicitation/create")
        .map(|l| l.frame.clone())
        .collect();
    assert_eq!(elicit_frames.len(), 2);

    let b1 = h
        .runtime
        .events(elicit_frames[0].clone(), &h.mapper, "parent elicit");
    let (parent_req_id, parent_payload) = match &b1[0] {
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

    let b2 = h
        .runtime
        .events(elicit_frames[1].clone(), &h.mapper, "subagent elicit");
    let subagent_req_id = match &b2[0] {
        AdapterEvent::PermissionRequest {
            external_request_id,
            ..
        } => external_request_id.clone(),
        other => panic!("expected subagent PermissionRequest, got {other:?}"),
    };
    assert_ne!(parent_req_id, subagent_req_id);

    let parent_answers: UserInputAnswers = serde_json::from_value(json!([
        { "questionId": "q0", "text": "preview-eu" },
        { "questionId": "q1", "selectedOption": "canary" }
    ]))
    .expect("parent answers");
    let wire1 = h.runtime.resolve(
        SageServerRequestId::parse(parent_req_id.as_str()).unwrap(),
        PermissionDecision::Answer(parent_answers),
        "resolve parent",
    );
    assert_eq!(wire1["id"], "elicit-parent-1");
    assert_eq!(wire1["result"]["action"], "accept");
    assert_eq!(wire1["result"]["content"]["q0_other"], "preview-eu");
    assert_eq!(wire1["result"]["content"]["q1"], "canary");

    let sub_answers: UserInputAnswers =
        serde_json::from_value(json!([{ "questionId": "q0", "selectedOption": "unit" }]))
            .expect("subagent answers");
    let wire2 = h.runtime.resolve(
        SageServerRequestId::parse(subagent_req_id.as_str()).unwrap(),
        PermissionDecision::Answer(sub_answers),
        "resolve subagent",
    );
    assert_eq!(wire2["id"], "elicit-subagent-1");
    assert_eq!(wire2["result"]["action"], "accept");
    assert_eq!(wire2["result"]["content"]["q0"], "unit");
}

#[test]
fn replay_scenario_5_session_load_resume_and_list_cwd_filtering_200_cap() {
    let mut h = ReplayHarness::new("s5-list");
    let lines = load_trace("session-lifecycle-list", &h.root, &h.foreign);
    h.init(inbound_response(&lines, 1));
    let importable = NativeRead::ImportableSessions {
        cursor: None,
        excluded: Vec::new(),
    };

    let list_req = h.runtime.native_read(&importable).expect("list");
    let list_wire = written(&mut h.runtime, list_req);
    let list_resp = with(inbound_response(&lines, 3), json!({"id": list_wire["id"]}));
    h.runtime.feed(list_resp, &h.mapper, "list response");
    let Some(NativeRpcReply::SessionsPage(page)) = h.runtime.take_native_rpc_reply() else {
        panic!("expected SessionsPage");
    };
    let ids: Vec<&str> = page.sessions.iter().map(|s| s.thread_id.as_str()).collect();
    assert_eq!(ids, vec!["agy-imported-win", "agy-imported-uri"]);
    assert_eq!(page.next_cursor.as_deref(), Some("cursor-page-2"));

    let list_cap_req = h.runtime.native_read(&importable).expect("list cap");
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
    let capped = reply(&cap_wire["id"], json!({"sessions": many}));
    h.runtime.feed(capped, &h.mapper, "capped list response");
    let Some(NativeRpcReply::SessionsPage(capped)) = h.runtime.take_native_rpc_reply() else {
        panic!("expected capped page");
    };
    assert_eq!(capped.sessions.len(), 200);

    let mut load_h = ReplayHarness::new("s5-load");
    load_h.init(inbound_response(&lines, 1));
    let external_session_id = ExternalId::new("sessionId", "agy-imported-win").unwrap();
    let load_wire = load_h.runtime.send(
        AdapterCommand::LoadSession {
            external_session_id,
        },
        "load session",
    );
    assert_eq!(load_wire["method"], "session/load");
    for update in lines.iter().filter(|l| {
        l.direction == "in"
            && l.frame.pointer("/params/sessionId") == Some(&json!("agy-imported-win"))
    }) {
        let batch = load_h.runtime.events(
            update.frame.clone(),
            &load_h.mapper,
            "replay update during load",
        );
        assert!(batch.iter().all(|e| matches!(e, AdapterEvent::Absorbed)));
    }
    let load_reply = with(inbound_response(&lines, 4), json!({"id": load_wire["id"]}));
    let load_ready = load_h
        .runtime
        .events(load_reply, &load_h.mapper, "load ready");
    assert!(has_ready(&load_ready, true));
    let load_caps = load_h.runtime.catalog_capabilities().expect("load caps");
    assert!(load_caps.native_session_compact);
    assert!(load_caps.goal.set);

    let mut resume_h = ReplayHarness::new("s5-resume");
    resume_h.init(inbound_response(&lines, 1));
    let resume = AdapterCommand::ResumeSession {
        external_session_id: ExternalId::new("sessionId", "agy-imported-uri").unwrap(),
        native_root: resume_h.root_str(),
        model: None,
    };
    let resume_wire = resume_h.runtime.send(resume, "resume session");
    assert_eq!(resume_wire["method"], "session/resume");
    let resume_reply = with(
        inbound_response(&lines, 5),
        json!({"id": resume_wire["id"]}),
    );
    let resume_ready = resume_h
        .runtime
        .events(resume_reply, &resume_h.mapper, "resume ready");
    assert!(has_ready(&resume_ready, false));
}

#[test]
fn replay_scenario_6_usage_limit_429_banner_and_durable_sqlite_row() {
    let mut h = ReplayHarness::new("s6-limit");
    let lines = load_trace("usage-limit-429", &h.root, &h.foreign);
    h.replay(&lines);
    h.runtime
        .prompt("Run deep analysis.", "m-limit", SessionAccessMode::Ask);

    let batch = h
        .runtime
        .feed(inbound_response(&lines, 3), &h.mapper, "429 prompt error");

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

    let (mut conn, _) = sage_acp_store::migration::open_or_migrate(Path::new(":memory:"))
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
        active_turn_steer: false,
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
    let mut h = ReplayHarness::new("s7-steer");
    let lines = load_trace("cancel-steer-eof", &h.root, &h.foreign);

    let (out_tx, out_rx) = mpsc::sync_channel::<Value>(8);
    let (in_tx, in_rx) = mpsc::sync_channel::<Value>(8);
    let cancel_barrier = Arc::new(Barrier::new(2));
    let cb = Arc::clone(&cancel_barrier);
    let agent_lines = lines.clone();

    let agent = thread::spawn(move || {
        assert_eq!(out_rx.recv().unwrap()["method"], "initialize");
        in_tx.send(inbound_response(&agent_lines, 1)).unwrap();

        assert_eq!(out_rx.recv().unwrap()["method"], "session/new");
        in_tx.send(inbound_response(&agent_lines, 2)).unwrap();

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
        cb.wait();

        let cancel = out_rx.recv().unwrap();
        assert_eq!(cancel["method"], "session/cancel");
        in_tx.send(inbound_response(&agent_lines, 3)).unwrap();
    });

    out_tx
        .send(h.runtime.send(AdapterCommand::Initialize, "init"))
        .unwrap();
    h.runtime
        .feed(in_rx.recv().unwrap(), &h.mapper, "init response");
    assert!(
        !h.runtime.capabilities().expect("caps").active_turn_steer,
        "Antigravity must never advertise active_turn_steer"
    );

    out_tx.send(h.open()).unwrap();
    h.runtime
        .feed(in_rx.recv().unwrap(), &h.mapper, "session ready");

    let prompt = h.runtime.prompt(
        "Audit the entire repository.",
        "m-s7-1",
        SessionAccessMode::Ask,
    );
    out_tx.send(prompt).unwrap();

    let pre = h
        .runtime
        .events(in_rx.recv().unwrap(), &h.mapper, "pre-steer update");
    assert!(has_item(&pre));
    assert!(matches!(
        h.runtime.command(AdapterCommand::Steer {
            prompt: Prompt::new("prompt", "Focus on src-tauri only.").unwrap(),
            client_message_id: RequiredText::new("msg", "m-s7-steer").unwrap(),
        }),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
    cancel_barrier.wait();

    out_tx
        .send(h.runtime.send(AdapterCommand::Cancel, "cancel"))
        .unwrap();
    let cancelled = h
        .runtime
        .events(in_rx.recv().unwrap(), &h.mapper, "cancel response");
    assert!(has_turn(&cancelled, TurnState::Cancelled));
    agent.join().expect("fake agent joined");

    let mut h_cancel = ReplayHarness::new("s7-defer-cancel");
    h_cancel.replay(&lines);
    let unwritten_prompt = h_cancel
        .runtime
        .command(prompt_command(
            "Cancel before write finishes",
            "m-s7-defer",
            SessionAccessMode::Ask,
        ))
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

    let mut h_eof = ReplayHarness::new("s7-eof");
    h_eof.replay(&lines);
    h_eof
        .runtime
        .prompt("Crash mid-stream", "m-s7-eof", SessionAccessMode::Ask);

    let eof_barrier = Arc::new(Barrier::new(2));
    let eb = Arc::clone(&eof_barrier);
    let (eof_tx, eof_rx) = mpsc::sync_channel::<Value>(4);
    let crash_agent = thread::spawn(move || {
        for text in ["Trailing ", "output before crash."] {
            eof_tx
                .send(update("agy-steer-session-1", chunk(text)))
                .unwrap();
        }
        eb.wait();
        drop(eof_tx);
    });

    let c1 = h_eof
        .runtime
        .events(eof_rx.recv().unwrap(), &h_eof.mapper, "first chunk");
    assert!(has_item(&c1));
    let c2 = h_eof
        .runtime
        .events(eof_rx.recv().unwrap(), &h_eof.mapper, "second chunk");
    assert!(matches!(c2.as_slice(), [AdapterEvent::Absorbed]));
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
    h.replay(&lines);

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
        let read = fs_read(900 + idx, "agy-smoke-session-1", bad_path);
        let resp = h
            .runtime
            .feed(read, &h.mapper, "fs/read_text_file returns refusal egress");
        let reply = wire(&resp.egress()[0]);
        assert_eq!(reply["error"]["code"], -32000, "{label} must fail closed");
        let serialized = reply.to_string();
        assert!(
            !serialized.contains(&h.root_str()) && !serialized.contains("secret.txt"),
            "{label} error must never leak raw native paths: {serialized}"
        );
    }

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
    let read = fs_read(
        999,
        "agy-smoke-session-1",
        escape_link.join("secret.txt").to_string_lossy(),
    );
    let link_resp = h.runtime.feed(read, &h.mapper, "escape link refused");
    assert_eq!(wire(&link_resp.egress()[0])["error"]["code"], -32000);
    let _ = std::fs::remove_dir(&escape_link);
}

#[test]
#[ignore = "requires locally installed signed-in agy CLI (non-destructive live smoke)"]
fn live_agy_v1_5_19_e2e_smoke() {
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

    let models = registration.launch_models(true).expect("agy models probe");
    assert!(!models.is_empty(), "expected non-empty model catalog");
    println!("probed {} grouped model families", models.len());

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

    let base = scratch("sage-agy-live-smoke");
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
                let _ = rt.try_feed(v, &mapper);
                continue;
            }
            if v.get("id").and_then(Value::as_u64) == Some(expected_id) {
                return v;
            }
        }
    };

    send(&runtime.send(AdapterCommand::Initialize, "init"));
    let init_resp = recv_response(1, &mut runtime);
    let init_batch = runtime.feed(init_resp, &mapper, "init ingest");
    assert!(matches!(
        init_batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    let native_root = sage_core::win32_path::simplified(&root)
        .to_string_lossy()
        .into_owned();
    let open = AdapterCommand::NewSession {
        native_root,
        model: None,
    };
    send(&runtime.send(open, "new session"));
    let open_resp = recv_response(2, &mut runtime);
    let open_batch = runtime.feed(open_resp, &mapper, "session/new ingest");
    assert!(has_ready(open_batch.events(), false));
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
}

#[test]
fn real_native_resource_mapper_resolves_slash_prefixed_windows_paths_for_reads_and_diffs() {
    use sage_acp_core::resource_mapper::{ConfiguredResourceRoot, NativeResourceMapper};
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
    let session = "agy-native-paths";

    h.runtime.send(AdapterCommand::Initialize, "init");
    let init = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true,
        "promptCapabilities": {"embeddedContext": true, "image": true}}});
    let init_batch = h.runtime.events(reply(1, init), &real_mapper, "init");
    assert!(matches!(
        &init_batch[0],
        AdapterEvent::Initialized { capabilities }
            if capabilities.collaboration_event_projection && capabilities.child_transcript_read
    ));

    h.open();
    let ready = modes_ready(session, "accept-edits", &THREE_MODES);
    h.runtime.feed(ready, &real_mapper, "session ready");
    h.runtime.prompt(
        "Read and edit alpha.txt",
        "m-native-1",
        SessionAccessMode::AcceptEdits,
    );

    let native_location = json!([{"path": alpha.to_string_lossy()}]);
    let read_start = json!({"kind": "read", "status": "in_progress", "title": "File alpha.txt",
        "locations": native_location});
    h.runtime.feed(
        update(session, tool_call("read-1", read_start)),
        &real_mapper,
        "read start",
    );
    let read_done = json!({"status": "completed", "title": format!("File {slash_prefixed}"),
        "locations": [{"path": slash_prefixed}]});
    let read_events = h.runtime.events(
        update(session, tool_update("read-1", read_done)),
        &real_mapper,
        "read done",
    );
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

    let edit_start = json!({"kind": "edit", "status": "in_progress", "title": "Edit alpha.txt",
        "locations": native_location});
    h.runtime.feed(
        update(session, tool_call("edit-1", edit_start)),
        &real_mapper,
        "edit start",
    );
    std::fs::write(&alpha, "line 1\nline 2 updated\n").expect("update alpha.txt on disk");
    let edit_done = json!({"status": "completed", "title": format!("Edit {slash_prefixed}"),
        "locations": [{"path": slash_prefixed}],
        "content": [{"type": "diff", "path": slash_prefixed,
            "oldText": "line 1\nline 2\n", "newText": "line 1\nline 2 updated\n"}]});
    let edit_events = h.runtime.events(
        update(session, tool_update("edit-1", edit_done)),
        &real_mapper,
        "edit done",
    );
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
        let initial_mode = if mode == SessionAccessMode::Ask {
            "default"
        } else {
            "accept-edits"
        };
        h.start(
            bare_init(),
            modes_ready("agy-safety", initial_mode, &THREE_MODES),
        );
        h.runtime.prompt("Plan and inspect", "m-safe", mode);

        for safe_update in [
            tool_call(
                "steps-1",
                json!({"name": "update_steps", "kind": "other", "status": "completed",
                    "rawInput": {"steps": [{"title": "Step 1", "status": "done"}]}}),
            ),
            tool_call(
                "focus-1",
                json!({"name": "update_focus", "kind": "other", "status": "completed",
                    "title": "Updating focus"}),
            ),
            tool_call(
                "sub-1",
                json!({"name": "invoke_subagent", "kind": "other", "status": "completed",
                    "rawInput": {"Role": "Auditor", "Prompt": "Inspect repo"}}),
            ),
            tool_call(
                "web-1",
                json!({"kind": "fetch", "status": "completed", "rawInput": {"query": "rust acp spec"}}),
            ),
        ] {
            let events = h.runtime.events(
                update("agy-safety", safe_update),
                &h.mapper,
                "safe tool must ingest",
            );
            assert!(
                !has_error(&events),
                "safe tool must not trigger safety abort in {mode:?}: {events:?}"
            );
        }

        let (mutating_kind, expected_code) = if mode == SessionAccessMode::Ask {
            ("edit", "askSafetyViolation")
        } else {
            ("execute", "acceptEditsSafetyViolation")
        };
        let mutation =
            json!({"kind": mutating_kind, "status": "completed", "title": "Unapproved mutation"});
        let violation = h.runtime.events(
            update("agy-safety", tool_call("mut-1", mutation)),
            &h.mapper,
            "unapproved mutation trips safety",
        );
        assert!(has_error_code(&violation, expected_code));
    }
}

const SUB: &str = "agy-sub-perm";

fn spawn_subagent(
    h: &mut ReplayHarness,
    tool_id: &str,
    role_prompt: [&str; 2],
    perm_id: &str,
    labels: [&str; 2],
) -> AdapterBatch {
    let [role, prompt] = role_prompt;
    let start = json!({"name": "invoke_subagent", "kind": "other", "status": "pending",
        "rawInput": {"Role": role, "Prompt": prompt}});
    h.runtime
        .feed(update(SUB, tool_call(tool_id, start)), &h.mapper, labels[0]);
    let tool = json!({"toolCallId": tool_id, "kind": "other"});
    h.runtime.feed(
        permission(perm_id, SUB, tool, allow_reject()),
        &h.mapper,
        labels[1],
    )
}

fn has_spawn_state(events: &[AdapterEvent], expected: &str) -> bool {
    events.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::ChildThreadItem {
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::Collaboration {
                    operation: Some(op),
                    agent_states,
                    ..
                },
                ..
            } if op.as_str() == "spawnAgent"
                && agent_states.as_slice()[0].1.as_str() == expected
        )
    })
}

#[test]
fn subagent_permission_request_supports_approve_and_decline_and_blocks_unapproved_completion() {
    let mut h = ReplayHarness::new("subagent-perm");
    h.start(
        bare_init(),
        modes_ready(SUB, "default", &[("default", "Ask")]),
    );
    h.runtime.prompt(
        "Delegate with permission",
        "m-sub-perm",
        SessionAccessMode::Ask,
    );

    let perm_allow = spawn_subagent(
        &mut h,
        "sub-allow",
        ["Explorer", "Inspect crates"],
        "perm-sub-1",
        [
            "subagent start",
            "subagent permission must not return OrphanToolUpdate",
        ],
    );
    let allow_req_id = permission_id(
        perm_allow.events(),
        "PermissionRequest emitted for subagent",
    );
    let allow_wire =
        h.runtime
            .resolve(allow_req_id, PermissionDecision::AllowOnce, "resolve allow");
    assert_eq!(allow_wire["id"], "perm-sub-1");
    let completed_events = h.runtime.events(
        update(SUB, completed("sub-allow")),
        &h.mapper,
        "approved subagent completion",
    );
    assert!(has_spawn_state(&completed_events, "completed"));
    assert!(!has_error(&completed_events));

    let perm_deny = spawn_subagent(
        &mut h,
        "sub-deny",
        ["Reviewer", "Review PR"],
        "perm-sub-2",
        ["subagent deny start", "subagent deny permission"],
    );
    let deny_req_id = permission_id(perm_deny.events(), "deny PermissionRequest");
    decline(&mut h.runtime, deny_req_id, "resolve deny");
    let late = h.runtime.events(
        update(SUB, completed("sub-deny")),
        &h.mapper,
        "late completed after decline",
    );
    assert!(has_spawn_state(&late, "interrupted"));
    assert!(late.contains(&AdapterEvent::IgnoredLate));
    assert!(!late.iter().any(|ev| matches!(
        ev,
        AdapterEvent::ChildThreadItem {
            payload: NormalizedPayload::Collaboration { agent_states, .. },
            ..
        } if agent_states.as_slice().iter().any(|(_, state)| state.as_str() == "completed")
    )));

    spawn_subagent(
        &mut h,
        "sub-rogue",
        ["Rogue", "Skip approval"],
        "perm-sub-3",
        ["rogue subagent start", "rogue permission"],
    );
    let violation = h.runtime.events(
        update(SUB, completed("sub-rogue")),
        &h.mapper,
        "rogue completion trips safety",
    );
    assert!(has_error_code(&violation, "askSafetyViolation"));
}
