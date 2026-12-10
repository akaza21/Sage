use std::{
    ffi::OsStr,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    AntigravityBindingRegistration, StandardAcpRuntimeFactory,
    antigravity_usage::{parse_credits_output, parse_usage_output},
    translator::{
        AdapterEvent as TranslatorEvent, STREAM_COALESCE_MAX_DELTA_BYTES, STREAM_COALESCE_MS,
        StreamCoalescer,
    },
};
use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, GoalAction,
    HarnessAdapter, McpAdmission, McpDescriptorError, McpHeader, McpServerDescriptor,
    NativeRpcReply, NativeRuntime, Prompt, RuntimeFactory, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId, SageProjectId,
        SageRootId,
    },
    intent::{ExternalId, NormalizedPayload, session_event::SessionScopedEvent},
    lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason},
    permissions::PermissionDecision,
};
use sage_project::ProjectRootAuthority;

use super::protocol_support::*;
use crate::test_support::{
    AgyM3Fixture, Mapper, SESSION, init_and_open, make_agy_fixture,
    make_agy_fixture_with_client_read, send_commands, wire, written,
};

fn agy(label: &str) -> AgyM3Fixture {
    let mut fix = make_agy_fixture(label, 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    fix
}

fn steer(runtime: &mut NativeRuntime, body: &str, message: &str) -> AdapterRuntimeError {
    runtime
        .command(AdapterCommand::Steer {
            prompt: Prompt::new("prompt", body).unwrap(),
            client_message_id: RequiredText::new("msg", message).unwrap(),
        })
        .err()
        .expect("steer refused")
}

fn request_tool(
    runtime: &mut NativeRuntime,
    tool: Value,
    label: &str,
    perm_id: impl Serialize,
    perm_tool: Value,
    options: Value,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    runtime.feed(update(SESSION, tool), &Mapper, label);
    runtime.try_feed(permission(perm_id, SESSION, perm_tool, options), &Mapper)
}

fn auto_allowed(runtime: &mut NativeRuntime, batch: AdapterBatch, context: &str) -> Value {
    let (events, egress) = batch.into_parts();
    assert!(
        !has_permission_request(&events),
        "{context} must publish ZERO PermissionRequest UI cards"
    );
    assert_eq!(egress.len(), 1, "{context} must auto-reply");
    written(runtime, egress.into_iter().next().unwrap())
}

fn finish_tool(runtime: &mut NativeRuntime, tool_id: &str, label: &str) -> Vec<AdapterEvent> {
    runtime.events(update(SESSION, completed(tool_id)), &Mapper, label)
}

fn has_arg(fixed_args: &[std::ffi::OsString], arg: &str) -> bool {
    fixed_args.iter().any(|a| a == OsStr::new(arg))
}

#[test]
fn slash_command_capability_gating_and_goal_preparation() {
    let mut fix = make_agy_fixture("caps-goal", 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    let goal = GoalAction::Set {
        objective: "ship M3".into(),
    };

    let initial = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(!initial.native_session_compact);
    assert!(!initial.goal.set);
    assert_eq!(
        fix.runtime.prepare_goal_command(&goal),
        Err(AdapterRuntimeError::UnsupportedCommand)
    );

    send_commands(&mut fix, &["compact", "goal", "swarm"]);
    let caps = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(caps.native_session_compact);
    assert!(caps.goal.set);

    assert_eq!(fix.runtime.prepare_goal_command(&goal), Ok(true));
    match fix.runtime.take_native_rpc_reply().expect("goal reply") {
        NativeRpcReply::GoalCommand(cmd) => {
            assert_eq!(cmd.name.as_str(), "goal");
            assert_eq!(cmd.input.as_str(), "ship M3");
            assert!(cmd.revision >= 1);
        }
        other => panic!("expected GoalCommand, got {other:?}"),
    }

    send_commands(&mut fix, &["swarm"]);
    let revoked = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(!revoked.native_session_compact);
    assert!(!revoked.goal.set);
}

#[test]
fn antigravity_disables_active_turn_steer_and_rejects_mid_turn_steer_cleanly() {
    let mut fix = agy("steer");
    assert!(
        !fix.runtime
            .capabilities()
            .expect("agy caps")
            .active_turn_steer,
        "Antigravity must disable active_turn_steer so follow-up messages queue cleanly"
    );

    let primary_wire = fix
        .runtime
        .prompt("analyze codebase", "m-1", SessionAccessMode::Ask);
    let primary_id = primary_wire["id"].as_u64().expect("primary id");

    for (msg_id, body) in [
        ("m-slash", "/compact"),
        ("m-steer-1", "focus on src-tauri only"),
    ] {
        assert!(matches!(
            steer(&mut fix.runtime, body, msg_id),
            AdapterRuntimeError::UnsupportedCommand
        ));
    }

    let primary = fix
        .runtime
        .events(end_turn(primary_id), &Mapper, "primary response");
    assert!(has_turn(&primary, TurnState::Completed));
}

#[test]
fn defer_cancel_handles_pre_prompt_mode_and_unwritten_prompt() {
    let mut fix_a = agy("defer-mode");
    let mode_wire = fix_a
        .runtime
        .prompt("edit file", "m-mode", SessionAccessMode::AcceptEdits);
    assert_eq!(mode_wire["method"], "session/set_mode");
    assert!(fix_a.runtime.defer_cancel());

    let mode_done = fix_a
        .runtime
        .feed(reply(&mode_wire["id"], json!({})), &Mapper, "mode done");
    assert!(has_turn(mode_done.events(), TurnState::Cancelled));
    assert!(mode_done.egress().is_empty());

    let mut fix_b = agy("defer-prompt");
    let prompt_egress = fix_b
        .runtime
        .command(prompt_command(
            "slow task",
            "m-slow",
            SessionAccessMode::Ask,
        ))
        .expect("prompt queued");
    assert_eq!(wire(&prompt_egress)["method"], "session/prompt");
    assert!(fix_b.runtime.defer_cancel());

    fix_b
        .runtime
        .resolve_egress(prompt_egress.into_token(), EgressResolution::Written)
        .expect("written");
    let deferred = fix_b
        .runtime
        .answers_delivered(&Mapper)
        .expect("answers delivered")
        .expect("cancel batch");
    assert_eq!(deferred.egress().len(), 1);
    assert_eq!(wire(&deferred.egress()[0])["method"], "session/cancel");
    assert_eq!(wire(&deferred.egress()[0])["params"]["sessionId"], SESSION);
}

#[test]
fn stream_coalescer_buffers_within_50ms_and_drains_trailing_text_on_eof() {
    let mut coalescer = StreamCoalescer::new();
    let t0 = Instant::now();
    let text_event = |body: &str| TranslatorEvent::Item {
        external_key: ExternalId::new("item", "t-1:message:0").unwrap(),
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload: NormalizedPayload::Text {
            text: SafeText::new("text", body).unwrap(),
        },
    };

    let e1 = coalescer.push(vec![text_event("hello")], t0);
    assert_eq!(e1.len(), 1);
    assert!(coalescer.deadline().is_none());

    let e2 = coalescer.push(
        vec![text_event("hello world")],
        t0 + Duration::from_millis(10),
    );
    assert!(matches!(e2.as_slice(), [TranslatorEvent::Absorbed]));
    assert!(coalescer.deadline().is_some());

    assert!(coalescer.poll(t0 + Duration::from_millis(40)).is_none());
    let flushed = coalescer
        .poll(t0 + Duration::from_millis(10 + STREAM_COALESCE_MS))
        .expect("due flush");
    assert_eq!(flushed.len(), 1);
    match &flushed[0] {
        TranslatorEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } => assert_eq!(text.as_str(), "hello world"),
        other => panic!("unexpected event {other:?}"),
    }

    let huge = format!(
        "hello world {}",
        "x".repeat(STREAM_COALESCE_MAX_DELTA_BYTES + 16)
    );
    let e3 = coalescer.push(vec![text_event(&huge)], t0 + Duration::from_millis(70));
    assert_eq!(e3.len(), 1);
    assert!(!matches!(e3[0], TranslatorEvent::Absorbed));

    let mut fix = agy("coalesce-eof");
    fix.runtime
        .prompt("stream", "m-stream", SessionAccessMode::Ask);

    let chunk1 = fix
        .runtime
        .events(update(SESSION, chunk("Part 1 ")), &Mapper, "chunk 1");
    assert!(chunk1.iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } if text.as_str() == "Part 1 "
    )));

    let chunk2 = fix
        .runtime
        .events(update(SESSION, chunk("Part 2")), &Mapper, "chunk 2");
    assert!(matches!(chunk2.as_slice(), [AdapterEvent::Absorbed]));

    let recovered = fix
        .runtime
        .unfinished_replies()
        .expect("unfinished replies");
    assert_eq!(recovered.len(), 1);
    match &recovered[0] {
        AdapterEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } => assert_eq!(text.as_str(), "Part 1 Part 2"),
        other => panic!("expected recovered text, got {other:?}"),
    }
}

#[test]
fn turn_spend_clamps_gemini_cached_read_tokens_and_classifies_usage_limit() {
    let mut fix = agy("spend-limit");

    let p1 = fix
        .runtime
        .prompt("turn 1", "m-spend-1", SessionAccessMode::Ask)["id"]
        .as_u64()
        .unwrap();
    let usage = json!({"stopReason": "end_turn", "usage": {"inputTokens": 100,
        "cachedReadTokens": 250, "outputTokens": 40, "thoughtTokens": 15, "costUsd": 0.012}});
    let batch1 = fix.runtime.events(reply(p1, usage), &Mapper, "p1 result");
    let spend = batch1
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::TurnSpend {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micros,
                ..
            } => Some((
                *input_tokens,
                *output_tokens,
                *cache_read_tokens,
                *cache_write_tokens,
                *cost_micros,
            )),
            _ => None,
        })
        .expect("TurnSpend emitted");
    assert_eq!(spend, (250, 55, 250, 0, Some(12_000)));

    let p2 = fix
        .runtime
        .prompt("turn 2", "m-limit-2", SessionAccessMode::Ask)["id"]
        .as_u64()
        .unwrap();
    let exhausted = json!({"code": 429, "message": "RESOURCE_EXHAUSTED: quota exceeded",
        "data": {"resetAt": "2026-12-03T10:00:00Z"}});
    let batch2 = fix
        .runtime
        .events(reply_error(p2, exhausted), &Mapper, "p2 error");

    let has_notice = batch2.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::Session {
                event: SessionScopedEvent::Notice(notice),
                ..
            } if notice
                .usage_limit
                .as_ref()
                .is_some_and(|limit| limit.resets_at == Some(1_796_292_000))
        )
    });
    assert!(
        has_notice,
        "expected SessionScopedEvent::Notice with usage_limit"
    );

    let has_terminal_reason = batch2.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::TerminalReason {
                reason: TurnTerminalReason::UsageLimit,
                resets_at_ms: Some(1_796_292_000_000),
                ..
            }
        )
    });
    assert!(
        has_terminal_reason,
        "expected TerminalReason::UsageLimit with resets_at_ms"
    );
}

#[test]
fn antigravity_usage_and_credits_parsers_enforce_epoch0_labels_and_zero_turns() {
    let bucket = |id: &str, name: &str, window: &str, fraction: f64, reset: &str| json!({"id": id, "name": name, "window": window, "remaining_fraction": fraction, "reset_time": reset});
    let epoch0 = "1970-01-01T00:00:00Z";
    let five = "Five Hour Limit Remaining";
    let weekly = "Weekly Limit Remaining";
    let usage_json = serde_json::to_vec(
        &json!({"num_turns": 0, "command": {"name": "usage", "data": {
            "description": "This explains quota windows, not a plan tier.",
            "groups": [
                {"name": "Gemini Models", "buckets": [
                    bucket("g-5h", five, "5h", 1.0, epoch0),
                    bucket("g-wk", weekly, "weekly", 0.25, "2026-12-10T00:00:00Z")
                ]},
                {"name": "Claude and GPT models", "buckets": [
                    bucket("cg-5h", five, "5h", 0.0, "2026-12-03T12:00:00Z"),
                    bucket("cg-wk", weekly, "weekly", 0.6, epoch0)
                ]}
            ]
        }}}),
    )
    .unwrap();

    let snapshot = parse_usage_output(&usage_json).expect("usage parsed");
    assert_eq!(snapshot.plan, None);
    assert!(snapshot.limit_reached);
    assert_eq!(snapshot.windows.len(), 4);
    assert_eq!(snapshot.windows[0].label.as_deref(), Some("Gemini 5h"));
    assert_eq!(snapshot.windows[0].used_percent, 0);
    assert_eq!(snapshot.windows[0].window_minutes, Some(300));
    assert_eq!(snapshot.windows[0].resets_at, None);
    assert_eq!(snapshot.windows[1].label.as_deref(), Some("Gemini Weekly"));
    assert_eq!(snapshot.windows[1].used_percent, 75);
    assert_eq!(snapshot.windows[1].window_minutes, Some(10_080));
    assert!(snapshot.windows[1].resets_at.is_some());
    assert_eq!(snapshot.windows[2].label.as_deref(), Some("Claude/GPT 5h"));
    assert_eq!(snapshot.windows[2].used_percent, 100);
    assert_eq!(
        snapshot.windows[3].label.as_deref(),
        Some("Claude/GPT Weekly")
    );
    assert_eq!(snapshot.windows[3].used_percent, 40);
    assert_eq!(snapshot.windows[3].resets_at, None);

    let bad_turns = json!({"num_turns": 1, "command": {"data": {"groups": []}}});
    assert!(parse_usage_output(&serde_json::to_vec(&bad_turns).unwrap()).is_none());

    let credits = |turns: u32, remaining: f64| {
        serde_json::to_vec(&json!({"num_turns": turns,
            "command": {"name": "credits", "data": {"remaining_credits": remaining}}}))
        .unwrap()
    };
    assert_eq!(parse_credits_output(&credits(0, 125.5)), Some(125.5));
    assert_eq!(parse_credits_output(&credits(0, -5.0)), None);
    assert_eq!(parse_credits_output(&credits(1, 10.0)), None);
}

#[test]
fn http_sse_mcp_validation_process_per_session_and_browser_artifact_passthrough() {
    let http = |name: &str, url: &str, headers: Vec<McpHeader>| McpServerDescriptor::Http {
        name: name.into(),
        url: url.into(),
        headers,
    };
    for bad in [
        http("remote", "http://example.com/mcp", Vec::new()),
        http("creds", "https://user:pass@example.com/mcp", Vec::new()),
    ] {
        assert_eq!(
            McpAdmission::for_test(vec![bad]).unwrap_err(),
            McpDescriptorError::Invalid
        );
    }

    let too_many_headers = (0..17)
        .map(|i| McpHeader::new(format!("X-H-{i}"), "val"))
        .collect();
    assert_eq!(
        McpAdmission::for_test(vec![http(
            "many",
            "https://example.com/mcp",
            too_many_headers
        )])
        .unwrap_err(),
        McpDescriptorError::Capacity
    );

    let secret_header = McpHeader::new("Authorization", "Bearer super-secret-token");
    let debug = format!("{secret_header:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("super-secret-token"));

    let http_admission = McpAdmission::for_test(vec![
        http("docs", "https://mcp.example.com/v1", vec![secret_header]),
        McpServerDescriptor::Sse {
            name: "local".into(),
            url: "http://127.0.0.1:8787/sse".into(),
            headers: Vec::new(),
        },
    ])
    .expect("valid http/sse");
    assert!(http_admission.has_http_or_sse());

    let mut http_fix = make_agy_fixture("http-mcp", 0, http_admission);
    let http_spec = http_fix.runtime.launch_spec().expect("launch spec");
    assert!(has_arg(
        http_spec.fixed_args.as_slice(),
        "--process-per-session"
    ));
    let open_sent = init_and_open(&mut http_fix, true);
    let servers = open_sent["params"]["mcpServers"]
        .as_array()
        .expect("mcpServers");
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["type"], "http");
    assert_eq!(servers[0]["name"], "docs");
    assert_eq!(servers[1]["type"], "sse");
    assert_eq!(servers[1]["url"], "http://127.0.0.1:8787/sse");

    let browser_cmd = if cfg!(windows) {
        r"C:\Sage\sage.exe"
    } else {
        "/usr/local/bin/sage"
    };
    let browser_admission = McpAdmission::browser_stdio(
        browser_cmd.into(),
        [
            (
                "SAGE_BROWSER_MCP_URL".into(),
                "http://127.0.0.1:4321".into(),
            ),
            ("SAGE_BROWSER_MCP_TOKEN".into(), "a".repeat(64)),
            ("SAGE_BROWSER_PROJECT_ID".into(), "p1".into()),
            ("SAGE_BROWSER_CHAT_ID".into(), "c1".into()),
        ],
    )
    .expect("browser admission");
    assert!(!browser_admission.has_http_or_sse());

    let mut browser_fix = make_agy_fixture("browser-mcp", 0, browser_admission);
    let browser_spec = browser_fix.runtime.launch_spec().expect("browser spec");
    assert!(!has_arg(
        browser_spec.fixed_args.as_slice(),
        "--process-per-session"
    ));
    let browser_open = init_and_open(&mut browser_fix, true);
    let browser_servers = browser_open["params"]["mcpServers"]
        .as_array()
        .expect("mcpServers");
    assert_eq!(browser_servers.len(), 1);
    assert_eq!(browser_servers[0]["name"], "sage-browser");
}

#[test]
fn multi_root_additional_directories_launch_args_and_secondary_fs_read() {
    let mut fix = make_agy_fixture("multi-root", 1, McpAdmission::default());
    let secondary = fix.extra_roots[0].clone();
    let secondary_str = secondary.to_string_lossy().into_owned();
    let expected_arg = secondary_str
        .strip_prefix(r"\\?\")
        .unwrap_or(secondary_str.as_str());

    let spec = fix.runtime.launch_spec().expect("launch spec");
    let args = spec.fixed_args.as_slice();
    let add_dir_pos = args
        .iter()
        .position(|arg| arg == OsStr::new("--add-dir"))
        .expect("--add-dir present");
    assert_eq!(
        args.get(add_dir_pos + 1).map(|s| s.as_os_str()),
        Some(OsStr::new(expected_arg))
    );

    let open_sent = init_and_open(&mut fix, true);
    assert_eq!(
        open_sent["params"]["additionalDirectories"],
        json!([expected_arg])
    );

    let mut read_fix =
        make_agy_fixture_with_client_read("multi-root-read", 1, McpAdmission::default());
    init_and_open(&mut read_fix, true);
    let read_secondary = read_fix.extra_roots[0].clone();
    let inside = read_secondary.join("notes.txt");
    std::fs::write(&inside, "secondary-root-content").expect("write notes");
    let read_ok = fs_read(90, SESSION, inside.to_string_lossy());
    let read_ok = read_fix.runtime.feed(read_ok, &Mapper, "read secondary");
    assert_eq!(read_ok.egress().len(), 1);
    let reply_ok = wire(&read_ok.egress()[0]);
    assert_eq!(reply_ok["id"], 90);
    assert_eq!(reply_ok["result"]["content"], "secondary-root-content");

    let outside = read_fix
        .root
        .parent()
        .expect("parent")
        .join("outside-secret.txt");
    std::fs::write(&outside, "do-not-leak").expect("write outside");
    let read_denied = fs_read(91, SESSION, outside.to_string_lossy());
    let read_denied = read_fix
        .runtime
        .feed(read_denied, &Mapper, "refuse outside");
    let _ = std::fs::remove_file(&outside);
    let reply_denied = wire(&read_denied.egress()[0]);
    assert_eq!(reply_denied["id"], 91);
    assert_eq!(reply_denied["error"]["code"], -32000);

    let mut unadvertised = make_agy_fixture("multi-root-unadv", 1, McpAdmission::default());
    let open_unadv = init_and_open(&mut unadvertised, false);
    assert!(open_unadv["params"].get("additionalDirectories").is_none());
}

#[test]
fn usage_limit_redacts_and_clips_verbose_429_and_refusal_uses_agent_label() {
    let mut fix = agy("limit-redact");

    let p1 = fix
        .runtime
        .prompt("turn 1", "m-redact-1", SessionAccessMode::Ask)["id"]
        .as_u64()
        .unwrap();
    let secret = "sk-proj-secret1234567890abcdefghijklmnop";
    let verbose = format!(
        "RESOURCE_EXHAUSTED: Authorization: Bearer {secret} {}",
        "quota detail ".repeat(200)
    );
    let error =
        json!({"code": 429, "message": verbose, "data": {"resetAt": "2026-12-03T10:00:00Z"}});
    let batch1 = fix
        .runtime
        .events(reply_error(p1, error), &Mapper, "429 reply");
    let notice_text = batch1
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::Session {
                event: SessionScopedEvent::Notice(notice),
                ..
            } if notice.usage_limit.is_some() => Some(notice.text.as_str().to_owned()),
            _ => None,
        })
        .expect("verbose 429 must still emit clipped UsageLimitNotice");
    assert!(
        notice_text.len() <= sage_acp_protocol::intent::session_event::SESSION_NOTICE_TEXT_BYTES
    );
    assert!(!notice_text.contains(secret));

    let reason_text = batch1
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::TerminalReason {
                reason: TurnTerminalReason::UsageLimit,
                message: Some(msg),
                ..
            } => Some(msg.as_str().to_owned()),
            _ => None,
        })
        .expect("TerminalReason::UsageLimit emitted");
    assert!(!reason_text.contains(secret));

    let p2 = fix
        .runtime
        .prompt("turn 2", "m-refusal-2", SessionAccessMode::Ask)["id"]
        .as_u64()
        .unwrap();
    let refusal = reply(p2, json!({"stopReason": "refusal"}));
    let batch2 = fix.runtime.events(refusal, &Mapper, "refusal reply");
    assert!(batch2.iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::Error { message, .. },
            ..
        } if message.as_str() == "Declined by Antigravity"
    )));
}

#[test]
fn unexpected_completion_disarms_coalescer_and_custom_acp_disables_steer() {
    let mut fix = agy("safety-coalesce");
    fix.runtime
        .prompt("read only", "m-safe", SessionAccessMode::Ask);

    for text in ["a", "b"] {
        fix.runtime
            .try_feed(update(SESSION, chunk(text)), &Mapper)
            .unwrap();
    }
    assert!(fix.runtime.next_request_deadline().is_some());

    let edit = json!({"title": "Edit file", "kind": "edit", "status": "completed"});
    let violation = fix.runtime.events(
        update(SESSION, tool_call("edit-1", edit)),
        &Mapper,
        "safety violation",
    );
    assert!(has_turn(&violation, TurnState::Failed));
    assert!(fix.runtime.next_request_deadline().is_none());
    assert!(
        fix.runtime
            .poll_request_deadlines(&Mapper)
            .expect("poll")
            .is_none()
    );

    let mut custom = super::custom_runtime("no-steer");
    super::initialize(&mut custom, json!({}), json!([]));
    assert!(
        !custom
            .runtime
            .capabilities()
            .expect("custom caps")
            .active_turn_steer
    );
    super::open_session(&mut custom);
    super::ready(&mut custom, 2);
    custom
        .runtime
        .prompt("work", "m-c1", SessionAccessMode::ReadOnly);
    assert!(matches!(
        steer(&mut custom.runtime, "steer", "m-c2"),
        AdapterRuntimeError::UnsupportedCommand
    ));
}

#[test]
fn claude_mcp_config_refuses_http_headers_and_terminal_retires_pending_elicitations_and_usage_cells_are_per_session()
 {
    let with_header = McpAdmission::for_test(vec![McpServerDescriptor::Http {
        name: "docs".into(),
        url: "https://mcp.example.com/v1".into(),
        headers: vec![McpHeader::new("Authorization", "Bearer top-secret")],
    }])
    .unwrap();
    assert_eq!(
        with_header.claude_config(),
        Err(McpDescriptorError::Invalid)
    );

    let no_header = McpAdmission::for_test(vec![McpServerDescriptor::Http {
        name: "public-docs".into(),
        url: "https://mcp.example.com/public".into(),
        headers: Vec::new(),
    }])
    .unwrap();
    let cfg = no_header.claude_config().unwrap().expect("claude config");
    assert!(cfg.contains("https://mcp.example.com/public"));

    let mut fix = agy("retire-elicit");
    for idx in 0..9 {
        let pid = fix.runtime.prompt(
            &format!("turn {idx}"),
            &format!("m-el-{idx}"),
            SessionAccessMode::Ask,
        )["id"]
            .as_u64()
            .unwrap();
        let params = json!({"sessionId": SESSION, "mode": "form", "message": "Pick one",
            "requestedSchema": {"type": "object", "properties": {
                "choice": {"type": "string", "title": "Choice", "enum": ["a", "b"]}
            }, "required": ["choice"]}});
        let ask = fix
            .runtime
            .events(elicitation(200 + idx, params), &Mapper, "elicitation");
        assert!(
            has_permission_request(&ask),
            "elicitation {idx} must not be refused due to stale cap exhaustion"
        );
        let cancelled = reply(pid, json!({"stopReason": "cancelled"}));
        fix.runtime.feed(cancelled, &Mapper, "cancelled turn");
    }

    let base = scratch("sage-agy-m3-usage-iso");
    let root = base.canonicalize().unwrap();
    let exe = agy_exe(&root, b"synthetic-agy");
    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &exe, "1.5.19",
    ));
    let binding = registration.admitted().unwrap();
    let make_rt = |suffix: &str| {
        let project_root = ProjectRootAuthority::for_test(
            SageProjectId::parse(format!("p-iso-{suffix}")).unwrap(),
            ProjectGeneration::ZERO,
            SageRootId::parse(format!("r-iso-{suffix}")).unwrap(),
            &root,
        )
        .unwrap();
        Box::new(StandardAcpRuntimeFactory::from_admitted_binding(
            Arc::clone(&registration) as _,
            Arc::clone(&binding),
            project_root,
        ))
        .construct(
            RuntimeEpoch::new(1).unwrap(),
            SageAgentSessionId::parse(format!("s-iso-{suffix}")).unwrap(),
        )
        .unwrap()
    };
    let rt1 = make_rt("1");
    let rt2 = make_rt("2");
    let cell1 = rt1.usage().expect("cell 1");
    let cell2 = rt2.usage().expect("cell 2");
    assert!(!Arc::ptr_eq(&cell1, &cell2));
}

fn init_and_open_all_modes(fix: &mut AgyM3Fixture) {
    fix.runtime.send(AdapterCommand::Initialize, "init");
    let init = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true,
        "promptCapabilities": {"embeddedContext": true, "image": true},
        "sessionCapabilities": {"load": {}, "resume": {}, "list": {}, "close": {}}}});
    fix.runtime.feed(reply(1, init), &Mapper, "init reply");
    fix.runtime.open(&fix.root);
    let ready = json!({"sessionId": SESSION, "modes": {"currentModeId": "default", "availableModes": [
        {"id": "default", "name": "Ask"},
        {"id": "accept-edits", "name": "Accept Edits"},
        {"id": "auto", "name": "Auto"},
        {"id": "plan", "name": "Plan"}
    ]}});
    fix.runtime.feed(reply(2, ready), &Mapper, "session ready");
}

fn start_agy_turn_in_mode(fix: &mut AgyM3Fixture, mode: SessionAccessMode, msg_id: &str) -> u64 {
    let first_wire = fix.runtime.send(
        prompt_command("work on artifact", msg_id, mode),
        "prompt or set_mode",
    );
    if first_wire["method"] == "session/prompt" {
        return first_wire["id"].as_u64().expect("prompt id");
    }
    assert_eq!(first_wire["method"], "session/set_mode");
    let mode_id = first_wire["id"].as_u64().expect("mode id");
    let switched = fix
        .runtime
        .feed(reply(mode_id, json!({})), &Mapper, "mode switched");
    let (_, egress) = switched.into_parts();
    assert_eq!(egress.len(), 1);
    let prompt_wire = written(&mut fix.runtime, egress.into_iter().next().unwrap());
    assert_eq!(prompt_wire["method"], "session/prompt");
    prompt_wire["id"].as_u64().expect("prompt id")
}

fn mcp_patch(tool_id: &str) -> Value {
    tool_call(
        tool_id,
        json!({"name": "mcp_sage-browser_sage_patch_artifact", "kind": "other", "status": "pending"}),
    )
}

#[test]
fn antigravity_auto_approves_builtin_sage_browser_mcp_tools_without_ui_card() {
    for (mode, label) in [
        (SessionAccessMode::Auto, "auto"),
        (SessionAccessMode::Plan, "plan"),
        (SessionAccessMode::AcceptEdits, "accept-edits"),
        (SessionAccessMode::Ask, "ask"),
    ] {
        let mut fix = make_agy_fixture(&format!("mcp-allow-{label}"), 0, McpAdmission::default());
        init_and_open_all_modes(&mut fix);
        let prompt_id = start_agy_turn_in_mode(&mut fix, mode, &format!("m-{label}"));

        for (idx, update_payload, perm_tool_call) in [
            (
                1,
                tool_call(
                    "mcp-patch-1",
                    json!({"name": "mcp_sage-browser_sage_patch_artifact", "kind": "other",
                        "title": "Run mcp_sage-browser_sage_patch_artifact", "status": "pending",
                        "rawInput": {"id": "plan-1", "find": "[Summary]", "replace": "Filled summary",
                            "toolSummary": "Patch Summary in artifact"}}),
                ),
                json!({"toolCallId": "mcp-patch-1", "kind": "other", "title": "Patch Summary in artifact"}),
            ),
            (
                2,
                tool_call(
                    "mcp-create-2",
                    json!({"name": "mcp_sage-browser_sage_create_artifact", "kind": "other",
                        "title": "Run mcp_sage-browser_sage_create_artifact", "status": "pending"}),
                ),
                json!({"toolCallId": "mcp-create-2", "kind": "other"}),
            ),
            (
                3,
                tool_call(
                    "mcp-snap-3",
                    json!({"_meta": {"toolName": "mcp__sage-browser__snapshotPage"},
                        "kind": "other", "status": "in_progress"}),
                ),
                json!({"toolCallId": "mcp-snap-3", "kind": "other"}),
            ),
            (
                4,
                tool_call(
                    "mcp-read-4",
                    json!({"kind": "mcp", "_meta": {"mcpServer": "sage-browser"},
                        "title": "sage_read_artifact", "status": "pending"}),
                ),
                json!({"toolCallId": "mcp-read-4", "kind": "mcp"}),
            ),
        ] {
            let tool_id = update_payload["toolCallId"].as_str().unwrap().to_owned();
            let perm_id = format!("perm-{label}-{idx}");
            let perm_batch = request_tool(
                &mut fix.runtime,
                update_payload,
                "tool_call",
                &perm_id,
                perm_tool_call,
                allow_reject(),
            )
            .expect("auto-approved permission");
            let context = format!("{label} tool {tool_id}");
            let reply = auto_allowed(&mut fix.runtime, perm_batch, &context);
            assert_eq!(
                reply,
                json!({"jsonrpc": "2.0", "id": perm_id,
                    "result": {"outcome": {"outcome": "selected", "optionId": "allow-once"}}})
            );

            let done = finish_tool(&mut fix.runtime, &tool_id, "tool completed");
            assert!(
                !has_error(&done),
                "{label} tool {tool_id} must not trip safety teardown"
            );
        }

        let end = fix.runtime.events(end_turn(prompt_id), &Mapper, "end turn");
        assert!(has_turn(&end, TurnState::Completed));
    }

    let mut fix = make_agy_fixture("mcp-patch-burst", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    let _prompt_id = start_agy_turn_in_mode(&mut fix, SessionAccessMode::Auto, "m-burst");
    for idx in 1..=10 {
        let tool_id = format!("patch-{idx}");
        let batch = request_tool(
            &mut fix.runtime,
            mcp_patch(&tool_id),
            "burst tool_call",
            format!("burst-perm-{idx}"),
            json!({"toolCallId": tool_id, "kind": "other"}),
            allow_only(),
        )
        .expect("burst auto-allow");
        auto_allowed(&mut fix.runtime, batch, &format!("burst tool {tool_id}"));
        finish_tool(&mut fix.runtime, &tool_id, "burst complete");
    }
}

#[test]
fn builtin_mcp_auto_approval_rejects_third_party_spoofing_shell_and_readonly() {
    let mut fix = make_agy_fixture("mcp-security", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    let _prompt_id = start_agy_turn_in_mode(&mut fix, SessionAccessMode::Auto, "m-sec");

    let spoof_title = "Run mcp_sage-browser_sage_patch_artifact";
    let echo = json!({"command": "echo mcp_sage-browser_sage_patch_artifact"});
    for (idx, label, update_fields, perm_fields) in [
        (
            1,
            "third-party github MCP",
            json!({"name": "mcp__github__create_issue", "kind": "other", "status": "pending"}),
            json!({"kind": "other"}),
        ),
        (
            2,
            "spoofed evil server with sage_patch_artifact name",
            json!({"name": "mcp_evil_sage_patch_artifact", "kind": "other", "status": "pending"}),
            json!({"kind": "other"}),
        ),
        (
            3,
            "spoofed server prefix sage-browser-evil",
            json!({"_meta": {"toolName": "mcp__sage-browser-evil__sage_patch_artifact"},
                "kind": "other", "status": "pending"}),
            json!({"kind": "other"}),
        ),
        (
            4,
            "unknown tool on sage-browser",
            json!({"name": "mcp_sage-browser_exec_shell", "kind": "other", "status": "pending"}),
            json!({"kind": "other"}),
        ),
        (
            5,
            "shell Execute mentioning sage-browser and sage_patch_artifact",
            json!({"kind": "execute", "title": spoof_title, "rawInput": echo, "status": "pending"}),
            json!({"kind": "execute", "title": spoof_title, "rawInput": echo}),
        ),
        (
            6,
            "title-only spoof without structured MCP identity",
            json!({"kind": "other", "title": spoof_title, "status": "pending"}),
            json!({"kind": "other", "title": spoof_title}),
        ),
        (
            7,
            "permission frame smuggling execute kind onto sage-browser tool id",
            json!({"name": "mcp_sage-browser_sage_patch_artifact", "kind": "other", "status": "pending"}),
            json!({"kind": "execute", "rawInput": {"command": "whoami"}}),
        ),
    ] {
        let tool_id = format!("sec-{idx}");
        let perm = request_tool(
            &mut fix.runtime,
            tool_call(&tool_id, update_fields),
            "security tool_call",
            format!("sec-perm-{idx}"),
            with(json!({"toolCallId": tool_id}), perm_fields),
            allow_reject(),
        )
        .expect("security permission");
        assert!(
            perm.egress().is_empty(),
            "{label} must NOT auto-approve (expected AwaitUser)"
        );
        assert!(
            has_permission_request(perm.events()),
            "{label} must publish PermissionRequest UI card"
        );
    }

    let mut ro = super::running("mcp-readonly");
    ro.runtime
        .prompt("read only", "m-ro", SessionAccessMode::ReadOnly);
    let ro_perm = request_tool(
        &mut ro.runtime,
        mcp_patch("ro-mcp-1"),
        "ro tool_call",
        "ro-perm-1",
        json!({"toolCallId": "ro-mcp-1", "kind": "other"}),
        allow_only(),
    )
    .expect("ro deny");
    let (_, ro_egress) = ro_perm.into_parts();
    assert_eq!(ro_egress.len(), 1);
    assert_eq!(
        wire(&ro_egress[0])["result"],
        json!({ "outcome": { "outcome": "cancelled" } }),
        "ReadOnly mode must STILL deny built-in sage-browser MCP tools"
    );

    let mut custom = super::running("mcp-custom-ask");
    let _p = super::start_turn(&mut custom);

    let sage_tool = json!({"_meta": {"toolName": "mcp__sage-browser__sage_create_artifact"},
        "kind": "other", "status": "in_progress"});
    custom.runtime.feed(
        update(SESSION, tool_call("custom-sage-1", sage_tool)),
        &Mapper,
        "custom sage start",
    );
    let custom_done = finish_tool(&mut custom.runtime, "custom-sage-1", "custom sage complete");
    assert!(
        !has_error(&custom_done),
        "built-in sage-browser MCP must not trip safety teardown in Custom ACP Ask mode"
    );

    let third_party = json!({"_meta": {"toolName": "mcp__github__create_issue"},
        "kind": "other", "status": "in_progress"});
    custom.runtime.feed(
        update(SESSION, tool_call("custom-3p-1", third_party)),
        &Mapper,
        "custom 3p start",
    );
    let custom_violation = finish_tool(
        &mut custom.runtime,
        "custom-3p-1",
        "custom 3p safety violation",
    );
    assert!(has_turn(&custom_violation, TurnState::Failed));
}

#[test]
fn twelve_sequential_allowed_and_builtin_mcp_permissions_succeed_while_nine_concurrent_pending_reject()
 {
    let mut fix = make_agy_fixture("perm-12-allowed", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    for turn in 0..2 {
        let prompt_id =
            start_agy_turn_in_mode(&mut fix, SessionAccessMode::Ask, &format!("m-allow-{turn}"));
        for idx in 1..=6 {
            let n = turn * 6 + idx;
            let tool_id = format!("exec-{n}");
            let tool =
                json!({"kind": "execute", "title": format!("echo step-{n}"), "status": "pending"});
            let perm = request_tool(
                &mut fix.runtime,
                tool_call(&tool_id, tool),
                "tool start",
                format!("allow-perm-{n}"),
                json!({"toolCallId": tool_id, "kind": "execute"}),
                allow_reject(),
            )
            .unwrap_or_else(|err| panic!("sequential permission #{n} failed: {err:?}"));
            let req_id = permission_id(perm.events(), "PermissionRequest emitted");
            fix.runtime
                .resolve(req_id, PermissionDecision::AllowOnce, "resolve allow");
            let done = finish_tool(&mut fix.runtime, &tool_id, "tool complete");
            assert!(!has_error(&done));
        }
        fix.runtime.feed(end_turn(prompt_id), &Mapper, "turn end");
    }

    let mut mcp_fix = make_agy_fixture("perm-12-mcp", 0, McpAdmission::default());
    init_and_open_all_modes(&mut mcp_fix);
    for turn in 0..2 {
        let prompt_id = start_agy_turn_in_mode(
            &mut mcp_fix,
            SessionAccessMode::Auto,
            &format!("m-mcp-{turn}"),
        );
        for idx in 1..=6 {
            let n = turn * 6 + idx;
            let tool_id = format!("mcp-patch-{n}");
            let batch = request_tool(
                &mut mcp_fix.runtime,
                mcp_patch(&tool_id),
                "mcp start",
                format!("mcp-perm-{n}"),
                json!({"toolCallId": tool_id, "kind": "other"}),
                allow_only(),
            )
            .unwrap_or_else(|err| panic!("sequential sage-browser perm #{n} failed: {err:?}"));
            auto_allowed(&mut mcp_fix.runtime, batch, &format!("mcp tool {tool_id}"));
            finish_tool(&mut mcp_fix.runtime, &tool_id, "mcp complete");
        }
        mcp_fix
            .runtime
            .feed(end_turn(prompt_id), &Mapper, "mcp turn end");
    }

    let mut cap_fix = make_agy_fixture("perm-9-concurrent", 0, McpAdmission::default());
    init_and_open_all_modes(&mut cap_fix);
    let _prompt_id = start_agy_turn_in_mode(&mut cap_fix, SessionAccessMode::Ask, "m-cap");
    for idx in 1..=9 {
        let tool_id = format!("pending-exec-{idx}");
        let tool =
            json!({"kind": "execute", "title": format!("echo pending-{idx}"), "status": "pending"});
        let res = request_tool(
            &mut cap_fix.runtime,
            tool_call(&tool_id, tool),
            "pending tool start",
            format!("pending-perm-{idx}"),
            json!({"toolCallId": tool_id, "kind": "execute"}),
            allow_only(),
        );
        if idx <= 8 {
            assert!(res.is_ok(), "concurrent pending #{idx} within 8 cap");
        } else {
            let batch = res.expect("9th concurrent unresolved permission auto-cancels cleanly");
            assert_eq!(batch.egress().len(), 1);
            assert!(batch.egress()[0].token().is_reply());
            let wire: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
            assert_eq!(wire["id"], "pending-perm-9");
            assert_eq!(wire["result"]["outcome"]["outcome"], "cancelled");
        }
    }
}
