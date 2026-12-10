use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, HarnessAdapter, NativeRead, NativeRpcReply,
    NativeRuntime, test_support::json_frame, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SageServerRequestId,
    intent::{ExternalId, ModelId, NormalizedPayload, session_event::SessionScopedEvent},
    lifecycle::{ItemLifecycle, ToolState},
    permissions::PermissionDecision,
    session_config::{Choices, ConfigId, ConfigIntent, ConfigKind, ConfigMutation},
};

use super::protocol_support::*;
use crate::test_support::{Mapper, SESSION, wire, written};

const MODES: [(&str, &str); 4] = [
    ("default", "Ask"),
    ("accept-edits", "Accept Edits"),
    ("plan", "Plan"),
    ("auto", "Auto"),
];

fn antigravity_runtime(label: &str) -> AgyRuntime {
    let dir = scratch(&format!("sage-agy-m2-{label}"));
    let root = dir.canonicalize().expect("canonical root");
    let executable = agy_exe(&root, b"synthetic-agy-m2");
    agy_runtime(dir, root, &executable, &format!("agy-{label}"))
}

fn read_enabled_runtime(label: &str) -> AgyRuntime {
    let dir = scratch(&format!("sage-acp-read-{label}"));
    let root = dir.canonicalize().expect("canonical root");
    let executable = agy_exe(&root, b"synthetic-agy-m2");
    agy_runtime_with_client_read(dir, root, &executable, &format!("read-{label}"))
}

fn init_agy(runtime: &mut NativeRuntime) {
    init_with_read_cap(runtime, false);
}

fn init_with_read_cap(runtime: &mut NativeRuntime, expect_read: bool) {
    let sent = runtime.send(AdapterCommand::Initialize, "init");
    assert_eq!(
        sent["params"]["clientCapabilities"]["fs"]["readTextFile"],
        expect_read
    );
    assert_eq!(
        sent["params"]["clientCapabilities"]["fs"]["writeTextFile"],
        false
    );
    assert!(sent["params"]["clientCapabilities"]["elicitation"].is_object());
    let init = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true,
        "promptCapabilities": {"embeddedContext": true, "image": true},
        "sessionCapabilities": {"load": {}, "resume": {}, "list": {}, "close": {}, "additionalDirectories": {}}}});
    let events = runtime.events(reply(1, init), &Mapper, "init reply");
    let AdapterEvent::Initialized { capabilities } = &events[0] else {
        panic!("expected Initialized");
    };
    assert!(capabilities.load_session);
    assert!(capabilities.resume_session);
    assert!(capabilities.native_session_import);
    assert!(capabilities.prompt_images);
    assert!(capabilities.prompt_resources);
}

fn select(id: &str, name: &str, current: &str, choices: &[(&str, &str)]) -> Value {
    let options: Vec<Value> = choices
        .iter()
        .map(|(value, name)| json!({"value": value, "name": name}))
        .collect();
    json!({"id": id, "name": name, "category": id, "type": "select", "currentValue": current, "options": options})
}

fn agy_modes_and_config(model: &str, efforts: &[&str]) -> Value {
    let models = [
        ("gemini-4-neon", "Gemini 4 Neon"),
        ("gemini-4-carbon", "Gemini 4 Carbon"),
        ("gemini-pro-orchestrator", "Orchestrator"),
    ];
    let mut config_options = vec![
        select("mode", "Mode", "default", &MODES),
        select("model", "Model", model, &models),
    ];
    if let Some(current) = efforts.first() {
        let pairs: Vec<(&str, &str)> = efforts.iter().map(|e| (*e, *e)).collect();
        config_options.push(select("thought_level", "Effort", current, &pairs));
    }
    let available: Vec<Value> = MODES
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    json!({"modes": {"currentModeId": "default", "availableModes": available}, "configOptions": config_options})
}

fn mode_update(mode: &str) -> Value {
    update(
        SESSION,
        json!({"sessionUpdate": "current_mode_update", "currentModeId": mode}),
    )
}

fn config_update(options: Value) -> Value {
    update(
        SESSION,
        json!({"sessionUpdate": "config_option_update", "configOptions": options}),
    )
}

fn open_agy_session(fix: &mut AgyRuntime) {
    init_agy(&mut fix.runtime);
    fix.runtime.open(&fix.root);
    let result = with(
        agy_modes_and_config("gemini-4-neon", &["high", "medium", "low", "xhigh"]),
        json!({"sessionId": SESSION}),
    );
    let events = fix
        .runtime
        .events(reply(2, result), &Mapper, "session open");
    assert!(has_ready(&events, false));
}

fn elicit_for_tool(
    fix: &mut AgyRuntime,
    tool: [&str; 3],
    elicit_id: &str,
    choices: [&str; 2],
) -> SageServerRequestId {
    let [tool_id, title, kind] = tool;
    let start = json!({"title": title, "kind": kind, "status": "in_progress"});
    fix.runtime.feed(
        update(SESSION, tool_call(tool_id, start)),
        &Mapper,
        "tool_call",
    );
    let properties = json!({"q1": {"type": "string", "enum": choices}});
    let params = with(
        form(SESSION, "Pick one", properties),
        json!({"toolCallId": tool_id}),
    );
    let events = fix
        .runtime
        .events(elicitation(elicit_id, params), &Mapper, "elicitation");
    permission_id(&events, "request id")
}

#[test]
fn load_resume_and_session_list_filter_mixed_windows_cwds_and_cap_200() {
    let mut fix = antigravity_runtime("session-ops");
    init_agy(&mut fix.runtime);

    let external_session_id = ExternalId::new("externalSessionId", SESSION).unwrap();
    let sent = fix.runtime.send(
        AdapterCommand::LoadSession {
            external_session_id,
        },
        "load session",
    );
    assert_eq!(sent["method"], "session/load");
    assert_eq!(sent["params"]["sessionId"], SESSION);
    assert!(!sent["params"]["cwd"].as_str().unwrap_or("").is_empty());

    let replay = update(SESSION, chunk("replayed history"));
    let replay = fix.runtime.events(replay, &Mapper, "absorb replay");
    assert_eq!(replay, vec![AdapterEvent::Absorbed]);

    let result = agy_modes_and_config("gemini-4-neon", &["high", "low"]);
    let ready = fix.runtime.events(reply(2, result), &Mapper, "load reply");
    assert!(has_ready(&ready, true));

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
        sessions.push(json!({"sessionId": format!("extra-{i}"), "cwd": native_cwd, "title": format!("Extra {i}")}));
    }
    let page = json!({"sessions": sessions, "nextCursor": "page-2"});
    fix.runtime
        .feed(reply(list_id, page), &Mapper, "list reply");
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

    let model = Some(ModelId::new("modelId", "gemini-4-carbon").unwrap());
    let native_root = fix.root.to_string_lossy().into_owned();
    fix.runtime.send(
        AdapterCommand::NewSession { native_root, model },
        "new session with model",
    );
    let open_result = with(
        agy_modes_and_config("gemini-4-neon", &["high", "medium", "low", "xhigh"]),
        json!({"sessionId": SESSION}),
    );
    let (events, mut egresses) = fix
        .runtime
        .feed(reply(2, open_result), &Mapper, "new session response")
        .into_parts();
    assert!(
        events.is_empty(),
        "SessionReady waits for initial model mutation"
    );
    assert_eq!(egresses.len(), 1);
    let set_model = written(&mut fix.runtime, egresses.pop().unwrap());
    assert_eq!(set_model["method"], "session/set_config_option");
    assert_eq!(set_model["params"]["configId"], "model");
    assert_eq!(set_model["params"]["value"], "gemini-4-carbon");

    let shrunk = agy_modes_and_config("gemini-4-carbon", &["high", "medium", "low"]);
    let ready_events =
        fix.runtime
            .events(reply(&set_model["id"], shrunk), &Mapper, "model response");
    assert!(has_ready(&ready_events, false));
    let config = fix.runtime.session_config().expect("config");
    assert_eq!(
        config.confirmed_model.as_ref().map(|m| m.id.as_str()),
        Some("gemini-4-carbon")
    );
    assert_eq!(
        config.confirmed_effort.as_ref().map(|e| e.as_str()),
        Some("high")
    );

    let rev = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("live snapshot")
        .config_revision;
    let intent = option_intent(&fix.owner, rev, "model", "gemini-pro-orchestrator");
    let wire_req = configured(&mut fix.runtime, &intent, "configure");
    let no_effort = agy_modes_and_config("gemini-pro-orchestrator", &[]);
    let ack = fix.runtime.events(
        reply(&wire_req["id"], no_effort),
        &Mapper,
        "orchestrator response",
    );
    assert!(ack.iter().any(|e| matches!(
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

    let choices = [
        ("Default", "Default"),
        ("gemini-pro-orchestrator", "Orchestrator"),
    ];
    let with_default = config_update(json!([select(
        "model",
        "Model",
        "gemini-pro-orchestrator",
        &choices
    )]));
    let update_events =
        fix.runtime
            .events(with_default, &Mapper, "config_option_update with Default");
    assert!(matches!(update_events.as_slice(), [AdapterEvent::Absorbed]));
    let rev_default = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("snapshot with Default")
        .config_revision;
    let default_intent = option_intent(&fix.owner, rev_default, "model", "Default");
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

    let refused = fix.runtime.command(prompt_command(
        "nope",
        "m-full",
        SessionAccessMode::FullAccess,
    ));
    assert_eq!(refused.err(), Some(AdapterRuntimeError::UnsupportedCommand));

    let set_wire = fix
        .runtime
        .prompt("edit file", "m-edit", SessionAccessMode::AcceptEdits);
    assert_eq!(set_wire["method"], "session/set_mode");
    assert_eq!(set_wire["params"]["modeId"], "accept-edits");

    let prompt_egress = fix
        .runtime
        .feed(
            reply(&set_wire["id"], json!({})),
            &Mapper,
            "mode ack emits prompt",
        )
        .into_parts()
        .1
        .pop()
        .expect("prompt egress");
    let prompt_wire = written(&mut fix.runtime, prompt_egress);
    assert_eq!(prompt_wire["method"], "session/prompt");

    let edit = json!({"title": "Edit src/lib.rs", "kind": "edit", "status": "completed"});
    let edit_done = update(SESSION, tool_call("tc-edit-1", edit));
    let edit_done = fix.runtime.events(edit_done, &Mapper, "edit completed");
    assert!(!has_error(&edit_done));

    let exec = json!({"title": "Run shell", "kind": "execute", "status": "completed"});
    let exec_violation = update(SESSION, tool_call("tc-exec-1", exec));
    let exec_violation = fix
        .runtime
        .events(exec_violation, &Mapper, "exec trips safety");
    assert!(has_error_code(
        &exec_violation,
        "acceptEditsSafetyViolation"
    ));
}

#[test]
fn eight_concurrent_elicitations_are_admitted_and_ninth_is_refused_until_written() {
    let mut fix = antigravity_runtime("elicitations");
    open_agy_session(&mut fix);
    fix.runtime
        .prompt("ask 8 questions", "m-elicit", SessionAccessMode::Ask);

    let mut request_ids = Vec::new();
    for i in 1..=8 {
        let properties = json!({"q0": {"type": "string", "title": "Choice", "enum": ["yes", "no"]},
            "q0_other": {"type": "string", "title": "Other"}});
        let params = form(SESSION, &format!("Subagent question {i}"), properties);
        let (events, egresses) = fix
            .runtime
            .feed(
                elicitation(format!("elicit-{i}"), params),
                &Mapper,
                "admit elicitation",
            )
            .into_parts();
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

    let one_choice = json!({"q0": {"type": "string", "enum": ["a"]}});
    let ninth = elicitation("elicit-9", form(SESSION, "Overflow", one_choice.clone()));
    let (events, egresses) = fix.runtime.feed(ninth, &Mapper, "9th refused").into_parts();
    assert!(events.is_empty());
    assert_eq!(wire(&egresses[0])["result"]["action"], "cancel");

    let first = SageServerRequestId::parse(request_ids[0].as_str()).unwrap();
    decline(&mut fix.runtime, first, "decline first");

    let tenth = elicitation("elicit-10", form(SESSION, "Now fits", one_choice));
    let tenth = fix.runtime.events(tenth, &Mapper, "10th admitted");
    assert!(matches!(
        tenth.first(),
        Some(AdapterEvent::PermissionRequest { .. })
    ));
}

#[test]
fn fs_read_text_file_reads_bounded_workspace_slices_and_refuses_unsafe_targets() {
    let mut fix = read_enabled_runtime("fs-read");
    init_with_read_cap(&mut fix.runtime, true);
    let new_req = fix.runtime.send(
        AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        },
        "new session",
    );
    fix.runtime.feed(
        reply(
            &new_req["id"],
            with(
                agy_modes_and_config("gemini-4-neon", &["high"]),
                json!({"sessionId": SESSION}),
            ),
        ),
        &Mapper,
        "ready",
    );

    let sample = fix.root.join("notes.txt");
    std::fs::write(&sample, "line1\nline2\nline3\nline4\n").expect("write sample");
    let binary = fix.root.join("bin.dat");
    std::fs::write(&binary, b"\x00\xff\xfe\x01").expect("write binary");
    let oversized = fix.root.join("huge.txt");
    std::fs::write(&oversized, "a".repeat(512 * 1024 + 10)).expect("write huge");
    let outside_dir = scratch("sage-agy-outside");
    let outside = outside_dir.join("secret.txt");
    std::fs::write(&outside, "secret").expect("write outside");
    let sample_path = sample.to_string_lossy().into_owned();

    let read_all = fs_read(40, SESSION, &sample_path);
    let read_all = fix.runtime.feed(read_all, &Mapper, "read all");
    assert_eq!(
        wire(&read_all.egress()[0])["result"]["content"],
        "line1\nline2\nline3\nline4\n"
    );

    let slice = json!({"sessionId": SESSION, "path": sample_path, "line": 2, "limit": 2});
    let slice = fix
        .runtime
        .feed(call(41, "fs/read_text_file", slice), &Mapper, "read slice");
    assert_eq!(
        wire(&slice.egress()[0])["result"]["content"],
        "line2\nline3\n"
    );

    let bad_params = json!({"sessionId": SESSION, "path": sample_path, "line": 0});
    let bad_params = fix.runtime.feed(
        call(42, "fs/read_text_file", bad_params),
        &Mapper,
        "bad params",
    );
    assert_eq!(wire(&bad_params.egress()[0])["error"]["code"], -32602);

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
            .feed(fs_read(id, SESSION, target), &Mapper, "refused response");
        let reply = wire(&resp.egress()[0]);
        assert_eq!(reply["error"]["code"], -32000, "target {id}");
        assert!(
            !reply["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("secret.txt")
        );
    }
}

#[test]
fn resume_session_sends_session_resume_and_opens_without_loaded_flag() {
    let mut fix = antigravity_runtime("resume-session");
    init_agy(&mut fix.runtime);

    let resume = AdapterCommand::ResumeSession {
        external_session_id: ExternalId::new("sessionId", "agy-resume-42").unwrap(),
        native_root: fix.root.to_string_lossy().into_owned(),
        model: None,
    };
    let wire_req = fix.runtime.send(resume, "resume session");
    assert_eq!(wire_req["method"], "session/resume");
    assert_eq!(wire_req["params"]["sessionId"], "agy-resume-42");

    let result = with(
        agy_modes_and_config("gemini-4-neon", &["high"]),
        json!({"sessionId": "agy-resume-42"}),
    );
    let ready_events =
        fix.runtime
            .events(reply(&wire_req["id"], result), &Mapper, "resume response");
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

    let open_wire = fix.runtime.open(&fix.root);
    let empty = json!({"sessionId": SESSION, "configOptions": []});
    fix.runtime.feed(
        reply(&open_wire["id"], empty),
        &Mapper,
        "empty config response",
    );
    assert!(fix.runtime.config_hydrating());

    let updated_cfg = agy_modes_and_config("gemini-4-carbon", &["low", "medium", "high"]);
    let batch = fix.runtime.feed(
        config_update(updated_cfg["configOptions"].clone()),
        &Mapper,
        "config_option_update",
    );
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

    let mode_events = fix
        .runtime
        .events(mode_update("plan"), &Mapper, "current_mode_update");
    assert!(matches!(mode_events.as_slice(), [AdapterEvent::Absorbed]));
    let live_after = fix.channel.live_snapshot(&fix.owner).expect("mode config");
    assert_eq!(live_after.config.current_mode(), Some("plan"));
}

#[test]
fn config_options_bounds_cap_options_choices_and_labels() {
    let mut fix = antigravity_runtime("config-bounds");
    init_agy(&mut fix.runtime);

    let long_label = "A".repeat(400);
    let many_options: Vec<Value> = (0..24)
        .map(|i| {
            json!({"id": format!("opt-{i}"), "name": format!("Option {i} {long_label}"),
            "type": "select", "currentValue": "val-0",
            "options": [
                {"value": "val-0", "name": format!("Choice 0 {long_label}")},
                {"value": "val-1", "name": "Choice 1"}
            ]})
        })
        .collect();

    let open_wire = fix.runtime.open(&fix.root);
    let result = json!({"sessionId": SESSION, "configOptions": many_options});
    fix.runtime.feed(
        reply(&open_wire["id"], result),
        &Mapper,
        "bounded config response",
    );

    let cfg = fix.runtime.session_config().expect("bounded config");
    assert_eq!(cfg.config_options.as_slice().len(), 16);
    let first = &cfg.config_options.as_slice()[0];
    assert!(first.name.as_str().chars().count() <= 256);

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
    let wide = json!([{"id": "wide-opt", "name": format!("Wide {long_label}"), "type": "select",
        "currentValue": "val-0", "options": many_choices}]);
    fix.runtime.feed(
        config_update(wide),
        &Mapper,
        "wide choices config_option_update",
    );

    let wide = fix.runtime.session_config().expect("wide config");
    assert_eq!(wide.config_options.as_slice().len(), 1);
    match &wide.config_options.as_slice()[0].kind {
        ConfigKind::Select { options, .. } => match options {
            Choices::Flat(choices) => {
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

    let caps = fix.runtime.capabilities().expect("caps");
    assert_eq!(caps.config_count, 3);
    assert_eq!(caps.model_count, 3);

    let narrow = fix
        .runtime
        .events(mode_update("plan"), &Mapper, "narrowing admitted");
    assert!(matches!(narrow.as_slice(), [AdapterEvent::Absorbed]));
    assert_eq!(
        fix.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );

    let escalate_mode = fix.runtime.try_feed(mode_update("auto"), &Mapper);
    assert_eq!(escalate_mode.err(), Some(AdapterRuntimeError::Frame));
    assert_eq!(
        fix.runtime.session_config().unwrap().current_mode(),
        Some("plan")
    );

    let choices = [("plan", "Plan"), ("auto", "Auto")];
    let escalate_opt = config_update(json!([select("mode", "Mode", "auto", &choices)]));
    let escalate_opt = fix.runtime.try_feed(escalate_opt, &Mapper);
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

    let rev = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("snapshot")
        .config_revision;
    let intent = option_intent(&fix.owner, rev, "thought_level", "high");
    let cfg_wire = configured(&mut fix.runtime, &intent, "configure");
    let racing_prompt =
        fix.runtime
            .command(prompt_command("plan", "m-race", SessionAccessMode::Plan));
    assert_eq!(racing_prompt.err(), Some(AdapterRuntimeError::Operation));

    let ack = agy_modes_and_config("gemini-4-neon", &["high"]);
    fix.runtime
        .feed(reply(&cfg_wire["id"], ack), &Mapper, "config ack");

    let set_wire = fix
        .runtime
        .prompt("research plan", "m-plan", SessionAccessMode::Plan);
    let prompt_batch = fix
        .runtime
        .feed(reply(&set_wire["id"], json!({})), &Mapper, "set_mode ack");
    let prompt_wire = written(
        &mut fix.runtime,
        prompt_batch.into_parts().1.into_iter().next().unwrap(),
    );

    for (tid, kind) in [("t-fetch", "fetch"), ("t-other", "other")] {
        let tool = json!({"title": tid, "kind": kind, "status": "completed"});
        let (events, egress) = fix
            .runtime
            .feed(
                update(SESSION, tool_call(tid, tool)),
                &Mapper,
                "non-mutating tool in Plan",
            )
            .into_parts();
        assert!(egress.is_empty(), "Plan must not cancel {kind}");
        assert!(!has_error(&events));
    }

    let exec = json!({"title": "Run shell", "kind": "execute", "status": "completed"});
    let (events, egress) = fix
        .runtime
        .feed(
            update(SESSION, tool_call("t-exec", exec)),
            &Mapper,
            "plan safety violation",
        )
        .into_parts();
    assert!(!egress.is_empty());
    assert!(has_error(&events));
    assert!(prompt_wire["id"].is_u64());
}

#[test]
fn initial_model_error_rejects_and_load_session_preserves_available_commands() {
    let mut err_fix = antigravity_runtime("init-model-err");
    init_agy(&mut err_fix.runtime);
    let model = Some(ModelId::new("modelId", "gemini-4-carbon").unwrap());
    let native_root = err_fix.root.to_string_lossy().into_owned();
    let open_wire = err_fix.runtime.send(
        AdapterCommand::NewSession { native_root, model },
        "new session",
    );
    let result = with(
        agy_modes_and_config("gemini-4-neon", &["high"]),
        json!({"sessionId": SESSION}),
    );
    let set_model = err_fix.runtime.feed(
        reply(&open_wire["id"], result),
        &Mapper,
        "initial model set",
    );
    let set_wire = written(
        &mut err_fix.runtime,
        set_model.into_parts().1.into_iter().next().unwrap(),
    );
    let unknown = json!({"code": -32602, "message": "unknown model"});
    let rejected = err_fix
        .runtime
        .try_feed(reply_error(&set_wire["id"], unknown), &Mapper);
    assert_eq!(
        rejected.err(),
        Some(AdapterRuntimeError::ConfigMutationRejected)
    );

    let mut load_fix = antigravity_runtime("load-commands");
    init_agy(&mut load_fix.runtime);
    let external_session_id = ExternalId::new("sessionId", "agy-load-cmds").unwrap();
    let load_wire = load_fix.runtime.send(
        AdapterCommand::LoadSession {
            external_session_id,
        },
        "load session",
    );
    let commands = json!({"sessionUpdate": "available_commands_update", "availableCommands": [
        {"name": "plan", "description": "Enter plan mode"},
        {"name": "compact", "description": "Compact context"}
    ]});
    load_fix.runtime.feed(
        update("agy-load-cmds", commands),
        &Mapper,
        "commands during load",
    );
    let result = agy_modes_and_config("gemini-4-neon", &["high"]);
    load_fix
        .runtime
        .feed(reply(&load_wire["id"], result), &Mapper, "load complete");
    let state = load_fix.runtime.available_commands().snapshot();
    assert_eq!(state.commands.len(), 2);
}

#[test]
fn fs_read_text_file_rejects_reparse_points_and_trailing_slash_paths() {
    let mut fix = read_enabled_runtime("fs-reparse");
    init_with_read_cap(&mut fix.runtime, true);
    let new_req = fix.runtime.send(
        AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        },
        "new session",
    );
    fix.runtime.feed(
        reply(
            &new_req["id"],
            with(
                agy_modes_and_config("gemini-4-neon", &["high"]),
                json!({"sessionId": SESSION}),
            ),
        ),
        &Mapper,
        "ready",
    );

    let sub = fix.root.join("real_dir");
    std::fs::create_dir_all(&sub).unwrap();
    let sample = sub.join("notes.txt");
    std::fs::write(&sample, "secret-inside\n").unwrap();

    for suffix in ["/", "\\"] {
        let path = format!("{}{suffix}", sample.to_string_lossy());
        let resp = fix.runtime.feed(
            fs_read(60, SESSION, path),
            &Mapper,
            "trailing slash refused",
        );
        assert_eq!(wire(&resp.egress()[0])["error"]["code"], -32000);
    }

    let inside_link = fix.root.join("inside_link");
    let outside_dir = sage_test_support::temp_dir::TestTempDir::new("sage-m2-link-out");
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
        let read = fs_read(id, SESSION, link_file.to_string_lossy());
        let resp = fix.runtime.feed(read, &Mapper, "reparse read refused");
        assert_eq!(
            wire(&resp.egress()[0])["error"]["code"],
            -32000,
            "reparse point {id} must fail closed"
        );
    }

    let _ = std::fs::remove_dir(&inside_link);
    let _ = std::fs::remove_dir(&outside_link);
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
    let cwd = fix.root.to_string_lossy();
    let sessions = json!({"sessions": [
        {"sessionId": "s-offset", "cwd": cwd, "title": "Offset", "updatedAt": "2026-04-16T05:30:00+05:30"},
        {"sessionId": "s-ms", "cwd": cwd, "title": "Millis", "updatedAt": 1776297600000i64}
    ]});
    fix.runtime
        .feed(reply(&wire_req["id"], sessions), &Mapper, "list response");
    let Some(NativeRpcReply::SessionsPage(page)) = fix.runtime.take_native_rpc_reply() else {
        panic!("expected SessionsPage");
    };
    assert_eq!(page.sessions.len(), 2);
    assert_eq!(page.sessions[0].updated_at, 1_776_297_600);
    assert_eq!(page.sessions[1].updated_at, 1_776_297_600);
}

#[test]
fn in_progress_to_pending_tool_update_admits_permission_request_and_completes() {
    let mut fix = antigravity_runtime("tool-pending-perm");
    open_agy_session(&mut fix);
    fix.runtime
        .prompt("read README", "m-read-pending", SessionAccessMode::Ask);

    let file_path = fix.root.join("README.md");
    std::fs::write(&file_path, "hello").expect("write readme");
    let path_str = file_path.to_string_lossy().into_owned();
    let fields = json!({"name": "read_file", "args": {"Path": path_str}, "kind": "read",
        "title": "File README.md", "locations": [{"path": path_str}], "rawInput": {"Path": path_str}});

    let start = tool_call(
        "call_read_1",
        with(fields.clone(), json!({"status": "in_progress"})),
    );
    let start = fix
        .runtime
        .events(update(SESSION, start), &Mapper, "tool_call in_progress");
    assert!(has_tool_state(&start, ToolState::InProgress));

    let paused = tool_update("call_read_1", with(fields, json!({"status": "pending"})));
    let paused = fix.runtime.events(
        update(SESSION, paused),
        &Mapper,
        "in_progress -> pending maps to WaitingForApproval",
    );
    assert!(paused.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Streaming,
            tool_state: Some(ToolState::WaitingForApproval),
            ..
        }
    )));

    let tool = json!({"toolCallId": "call_read_1", "title": "File README.md", "kind": "read"});
    let options = json!([
        {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
        {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"}
    ]);
    let perm = fix.runtime.events(
        permission("perm-read-1", SESSION, tool, options),
        &Mapper,
        "permission request admitted",
    );
    let request_id = permission_id(&perm, "permission request event");
    fix.runtime
        .resolve(request_id, PermissionDecision::AllowOnce, "approve");

    let resumed = tool_update(
        "call_read_1",
        json!({"status": "in_progress", "kind": "read"}),
    );
    let resumed = fix
        .runtime
        .events(update(SESSION, resumed), &Mapper, "resumed in_progress");
    assert!(has_tool_state(&resumed, ToolState::InProgress));
    let completed = tool_update(
        "call_read_1",
        json!({"status": "completed", "kind": "read"}),
    );
    let completed = fix
        .runtime
        .events(update(SESSION, completed), &Mapper, "completed read tool");
    assert!(has_tool_state(&completed, ToolState::Completed));
}

#[test]
fn ask_question_elicitation_in_ask_mode_completes_without_protocol_or_safety_failure() {
    let mut fix = antigravity_runtime("ask-question-live");
    open_agy_session(&mut fix);
    fix.runtime
        .prompt("ask me A or B", "m-ask-q", SessionAccessMode::Ask);

    let tool_args = json!({"questions": [{"is_multi_select": false,
        "options": ["(Recommended) A", "B"], "question": "Pick A or B?"}]});
    let fields = json!({"name": "ask_question", "args": tool_args, "kind": "other",
        "title": "Run ask_question", "rawInput": tool_args});
    let started = tool_call(
        "call_ask_1",
        with(fields.clone(), json!({"status": "in_progress"})),
    );
    fix.runtime
        .feed(update(SESSION, started), &Mapper, "ask_question started");
    let paused = tool_update("call_ask_1", with(fields, json!({"status": "pending"})));
    fix.runtime.feed(
        update(SESSION, paused),
        &Mapper,
        "ask_question paused pending elicitation",
    );

    let properties = json!({
        "q1": {"type": "string", "title": "Pick A or B?",
            "oneOf": [{"const": "1", "title": "(Recommended) A"}, {"const": "2", "title": "B"}]},
        "q1_other": {"type": "string", "title": "Other", "description": "Optional free-form answer"}
    });
    let params = with(
        form(SESSION, "The agent has a question.", properties),
        json!({"toolCallId": "call_ask_1"}),
    );
    let elicit = fix
        .runtime
        .events(elicitation("1", params), &Mapper, "elicitation admitted");
    let (request_id, user_input) = elicit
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

    let reply_wire = fix.runtime.resolve(
        SageServerRequestId::parse(request_id.as_str()).unwrap(),
        PermissionDecision::Answer(answer("q1", "(Recommended) A")),
        "answer elicitation",
    );
    assert_eq!(reply_wire["result"]["action"], "accept");
    assert_eq!(reply_wire["result"]["content"]["q1"], "1");

    let resumed = tool_update(
        "call_ask_1",
        json!({"status": "in_progress", "kind": "other"}),
    );
    fix.runtime
        .feed(update(SESSION, resumed), &Mapper, "ask_question resumed");
    let done = tool_update(
        "call_ask_1",
        json!({"status": "completed", "kind": "other"}),
    );
    let events = fix
        .runtime
        .events(update(SESSION, done), &Mapper, "ask_question completed");
    assert!(
        !has_error(&events),
        "answered elicitation tool must not trigger safety violation: {events:?}"
    );
    assert!(has_tool_state(&events, ToolState::Completed));
}

#[test]
fn declined_elicitation_still_trips_ask_safety_violation_on_tool_completion() {
    let mut fix = antigravity_runtime("ask-elicitation-declined");
    open_agy_session(&mut fix);
    fix.runtime
        .prompt("ask a question", "m-ask-decline", SessionAccessMode::Ask);

    let tool = ["call_declined_1", "Ask question", "other"];
    let request_id = elicit_for_tool(&mut fix, tool, "elicit-decline-1", ["a", "b"]);
    decline(&mut fix.runtime, request_id, "deny elicitation");

    let done = tool_update(
        "call_declined_1",
        json!({"status": "completed", "kind": "other"}),
    );
    let violation = fix
        .runtime
        .events(update(SESSION, done), &Mapper, "completed trips safety");
    assert!(has_error_code(&violation, "askSafetyViolation"));
}

#[test]
fn accepted_elicitation_never_authorizes_mutating_execute_tool_completion() {
    let mut fix = antigravity_runtime("ask-elicitation-execute");
    open_agy_session(&mut fix);
    fix.runtime
        .prompt("run something", "m-ask-exec", SessionAccessMode::Ask);

    let tool = ["call_exec_1", "Run shell", "execute"];
    let request_id = elicit_for_tool(&mut fix, tool, "elicit-exec-1", ["yes", "no"]);
    fix.runtime.resolve(
        request_id,
        PermissionDecision::Answer(answer("q1", "yes")),
        "answer elicitation",
    );

    let done = tool_update(
        "call_exec_1",
        json!({"status": "completed", "kind": "execute"}),
    );
    let violation = fix.runtime.events(
        update(SESSION, done),
        &Mapper,
        "execute completion trips safety",
    );
    assert!(has_error_code(&violation, "askSafetyViolation"));
}

#[test]
fn accepted_elicitation_in_turn_one_does_not_authorize_reused_tool_id_in_turn_two() {
    let mut fix = antigravity_runtime("ask-elicitation-cross-turn");
    open_agy_session(&mut fix);
    let p1_wire = fix
        .runtime
        .prompt("turn 1", "m-turn-1", SessionAccessMode::Ask);

    let tool = ["call_reused", "Ask question", "other"];
    let request_id = elicit_for_tool(&mut fix, tool, "elicit-turn1", ["a", "b"]);
    fix.runtime.resolve(
        request_id,
        PermissionDecision::Answer(answer("q1", "a")),
        "answer turn 1 elicitation",
    );
    let done = tool_update(
        "call_reused",
        json!({"status": "completed", "kind": "other"}),
    );
    fix.runtime
        .feed(update(SESSION, done), &Mapper, "turn 1 completed");
    fix.runtime
        .feed(end_turn(&p1_wire["id"]), &Mapper, "turn 1 end");

    fix.runtime
        .prompt("turn 2", "m-turn-2", SessionAccessMode::Ask);
    let reused = json!({"title": "Unapproved tool", "kind": "other", "status": "completed"});
    let violation = fix.runtime.events(
        update(SESSION, tool_call("call_reused", reused)),
        &Mapper,
        "reused tool id in turn 2 must trip safety",
    );
    assert!(has_error_code(&violation, "askSafetyViolation"));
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

    let rev1 = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("rev1")
        .config_revision;
    let intent = ConfigIntent {
        owner: fix.owner.clone(),
        expected_config_revision: rev1,
        mutation: ConfigMutation::Mode(ConfigId::new("modeId", "auto").unwrap()),
    };
    let mode_wire = configured(&mut fix.runtime, &intent, "configure auto");
    let mode_events =
        fix.runtime
            .events(reply(&mode_wire["id"], json!({})), &Mapper, "mode response");
    assert_idle_admissible(&mode_events);
    assert!(!fix.runtime.config_pending());
    assert_eq!(
        fix.runtime
            .session_config()
            .as_ref()
            .and_then(|c| c.current_mode()),
        Some("auto")
    );

    let rev2 = fix
        .channel
        .live_snapshot(&fix.owner)
        .expect("rev2")
        .config_revision;
    let intent = option_intent(&fix.owner, rev2, "thought_level", "low");
    let effort_wire = configured(&mut fix.runtime, &intent, "configure low");
    let low_result = agy_modes_and_config("gemini-4-neon", &["low", "medium", "high", "xhigh"]);
    let effort_events = fix.runtime.events(
        reply(&effort_wire["id"], low_result),
        &Mapper,
        "effort response",
    );
    assert_idle_admissible(&effort_events);
    assert!(!fix.runtime.config_pending());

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
        let intent = option_intent(&fix.owner, rev, "model", target_model);
        let wire_req = configured(&mut fix.runtime, &intent, "switch model");
        let next_cfg = agy_modes_and_config(target_model, efforts);
        let events = fix.runtime.events(
            reply(&wire_req["id"], next_cfg),
            &Mapper,
            "model switch response",
        );
        assert_idle_admissible(&events);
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
            let Some(ConfigKind::Select {
                options: Choices::Flat(choices),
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
    let commands = Arc::new(sage_acp_core::CommandChannel::default());
    let notices = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let notices_sink = Arc::clone(&notices);
    commands.set_sink(Arc::new(move |notice| {
        notices_sink.lock().unwrap().push(notice.revision);
    }));
    commands.reserve(fix.owner.clone());
    fix.runtime
        .attach_commands(fix.owner.clone(), Arc::clone(&commands));

    open_agy_session(&mut fix);

    let available = json!({"sessionUpdate": "available_commands_update", "availableCommands": [
        {"name": "goal", "description": "Run until done."},
        {"name": "compact", "description": "Compact history."},
        {"name": "plan", "description": "Plan carefully."},
        {"name": "swarm", "description": "Run a swarm."}
    ]});
    fix.runtime
        .receive_command_update(&json_frame(&update(SESSION, available)))
        .expect("receive_command_update");

    assert_eq!(notices.lock().unwrap().as_slice(), &[1]);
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

#[test]
fn fs_read_text_file_handles_large_files_encoded_overflow_and_followup_reads() {
    let mut fix = read_enabled_runtime("fs-large-incident");
    init_with_read_cap(&mut fix.runtime, true);
    let new_req = fix.runtime.send(
        AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        },
        "new session",
    );
    fix.runtime.feed(
        reply(
            &new_req["id"],
            with(
                agy_modes_and_config("gemini-4-neon", &["high"]),
                json!({"sessionId": SESSION}),
            ),
        ),
        &Mapper,
        "ready",
    );

    let css_57k = fix.root.join("global.css");
    let css_body = "a".repeat(57 * 1024);
    std::fs::write(&css_57k, &css_body).unwrap();
    let big_300k = fix.root.join("big.txt");
    let big_body = "b".repeat(300 * 1024);
    std::fs::write(&big_300k, &big_body).unwrap();
    let over_600k = fix.root.join("over.txt");
    std::fs::write(&over_600k, "c".repeat(600 * 1024)).unwrap();
    let escape_200k = fix.root.join("escaped.txt");
    // 200 KiB of \x01 is valid UTF-8 under 512 KiB raw, but JSON-escapes 6x (~1.2 MiB > 1 MiB).
    std::fs::write(&escape_200k, "\x01".repeat(200 * 1024)).unwrap();

    // 57 KiB & 300 KiB succeed as non-control, idle-writable HarnessReply frames.
    for (id, path, expected) in [(70, &css_57k, &css_body), (71, &big_300k, &big_body)] {
        let batch = fix.runtime.feed(
            fs_read(id, SESSION, path.to_string_lossy().as_ref()),
            &Mapper,
            "large read",
        );
        assert_eq!(batch.egress().len(), 1);
        let egress = &batch.egress()[0];
        assert!(egress.token().is_reply());
        assert!(!egress.token().is_control());
        assert!(egress.token().idle_writable());
        assert_eq!(wire(egress)["result"]["content"], expected.as_str());
        // QueueRejected degrades without MandatoryDenyTeardown; DeliveryUnknown returns ReplyUndeliverable.
        assert_eq!(
            fix.runtime.resolve_egress(
                egress.token().clone(),
                sage_acp_core::EgressResolution::QueueRejected
            ),
            Ok(())
        );
    }

    // 600 KiB raw cap and 200 KiB escape-heavy (>1 MiB encoded) both return clean -32000 replies.
    for (id, path, expected_msg) in [
        (72, &over_600k, "Request refused"),
        (73, &escape_200k, "Response too large; use line/limit"),
    ] {
        let batch = fix.runtime.feed(
            fs_read(id, SESSION, path.to_string_lossy().as_ref()),
            &Mapper,
            "oversize read refusal",
        );
        let egress = &batch.egress()[0];
        assert!(egress.token().is_reply());
        assert!(!egress.token().is_control());
        let reply = wire(egress);
        assert_eq!(reply["error"]["code"], -32000);
        assert_eq!(reply["error"]["message"], expected_msg);
    }

    // Multi-state check: a follow-up read after downgraded replies succeeds cleanly.
    let followup = fix.runtime.feed(
        fs_read(74, SESSION, css_57k.to_string_lossy().as_ref()),
        &Mapper,
        "followup read",
    );
    assert_eq!(wire(&followup.egress()[0])["result"]["content"], css_body);

    // DeliveryUnknown on a reply stays fatal with ReplyUndeliverable (not MandatoryDenyTeardown).
    let token = followup.egress()[0].token().clone();
    assert_eq!(
        fix.runtime
            .resolve_egress(token, sage_acp_core::EgressResolution::DeliveryUnknown),
        Err(AdapterRuntimeError::ReplyUndeliverable)
    );
}

#[test]
fn antigravity_refuses_client_fs_read_and_write_without_teardown() {
    let mut fix = antigravity_runtime("fs-disabled");
    open_agy_session(&mut fix);

    let sample = fix.root.join("notes.txt");
    std::fs::write(&sample, "hello\n").unwrap();
    let path = sample.to_string_lossy().into_owned();

    let read = fix
        .runtime
        .feed(fs_read(80, SESSION, &path), &Mapper, "read refused");
    assert_eq!(wire(&read.egress()[0])["error"]["code"], -32000);
    assert!(read.egress()[0].token().is_reply());
    assert!(!read.egress()[0].token().is_control());

    let write = fix.runtime.feed(
        call(
            81,
            "fs/write_text_file",
            json!({"sessionId": SESSION, "path": path, "content": "mutated"}),
        ),
        &Mapper,
        "write refused",
    );
    assert_eq!(wire(&write.egress()[0])["error"]["code"], -32000);
    assert!(write.egress()[0].token().is_reply());
    assert_eq!(std::fs::read_to_string(&sample).unwrap(), "hello\n");
}

#[test]
fn oversized_response_for_pending_prompt_is_violation_while_unknown_id_is_dropped() {
    use sage_acp_core::{EnvelopeId, OversizedResponseOutcome};

    let mut fix = antigravity_runtime("oversize-pending");
    open_agy_session(&mut fix);
    let sent = fix
        .runtime
        .prompt("hello", "msg-oversize", SessionAccessMode::WorkspaceWrite);
    let pending_id = sent["id"].as_u64().expect("numeric prompt id");

    assert_eq!(
        fix.runtime
            .accept_oversized_response(&EnvelopeId::Num(pending_id)),
        OversizedResponseOutcome::Violation
    );
    assert_eq!(
        fix.runtime
            .accept_oversized_response(&EnvelopeId::Num(pending_id + 999)),
        OversizedResponseOutcome::Unknown
    );
}
