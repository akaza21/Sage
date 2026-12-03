//! Milestone 3 (`AGY-07`, `AGY-08`, `AGY-09`) behavioral tests covering:
//! - `available_commands_update` -> `catalog_capabilities` (`/compact`, `/goal`) + `prepare_goal_command`
//! - Leading `/` prompt context suppression (preserving attached files/resources)
//! - Mid-turn `AdapterCommand::Steer` non-terminal guard & rejection rules
//! - `defer_cancel` early-stop guard (both pre-prompt `SetMode` and queued `session/prompt`)
//! - 50ms streaming delta coalescer (`StreamCoalescer`) and EOF/crash `unfinished_replies()` drain
//! - `TurnSpend` Gemini `cachedReadTokens` clamping & `UsageLimit` notice + terminal reason
//! - Antigravity `/usage` (epoch-0 sentinel, group-disambiguated labels, `plan = None`) & `/credits`
//! - HTTP/SSE MCP validation, redaction, `--process-per-session`, Windows `sage-browser` passthrough
//! - Multi-root `additionalDirectories`, `--add-dir`, and secondary-root `fs/read_text_file`

use std::{
    ffi::OsStr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
    acp::{
        attached_context::{AttachedContext, AttachedContexts, effective_prompt},
        bindings::{
            adapter::{
                AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, HarnessAdapter,
            },
            runtime::{NativeRuntime, RuntimeFactory},
            standard_acp::{
                AntigravityBindingRegistration, StandardAcpRuntimeFactory,
                antigravity_usage::{parse_credits_output, parse_usage_output},
                custom_executable::write_test_executable,
                translator::{
                    AdapterEvent as TranslatorEvent, STREAM_COALESCE_MAX_DELTA_BYTES,
                    STREAM_COALESCE_MS, StreamCoalescer,
                },
            },
        },
        goal::{GoalAction, NativeRpcReply},
        mcp::{McpAdmission, McpDescriptorError, McpHeader, McpServerDescriptor},
        service::prompt_files::{Resource, Resources},
        transcript_quote::Prompt,
    },
    project_registry::ProjectRootAuthority,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId, SageProjectId,
        SageRootId,
    },
    intent::{ExternalId, NormalizedPayload, session_event::SessionScopedEvent},
    lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason},
};

use super::{Mapper, SESSION, frame, wire, written};

struct AgyM3Fixture {
    root: PathBuf,
    extra_roots: Vec<PathBuf>,
    runtime: NativeRuntime,
}

impl Drop for AgyM3Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        for extra in &self.extra_roots {
            let _ = std::fs::remove_dir_all(extra);
        }
    }
}

fn make_agy_fixture(label: &str, extra_count: usize, mcp: McpAdmission) -> AgyM3Fixture {
    let base = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-m3-{label}-{}", uuid::Uuid::new_v4()));
    let root = base.join("primary");
    std::fs::create_dir_all(&root).expect("primary root");
    let root = root.canonicalize().expect("canonical primary");
    let exe_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let executable = root.join(exe_name);
    write_test_executable(&executable, b"synthetic-agy-m3");

    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &executable,
        "1.5.19",
    ));
    let binding = registration.admitted().expect("admitted");
    let project_id = SageProjectId::parse(format!("project-m3-{label}")).unwrap();
    let project_root = ProjectRootAuthority::for_test(
        project_id.clone(),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-m3-{label}-0")).unwrap(),
        &root,
    )
    .expect("primary authority");

    let mut extra_roots = Vec::new();
    let mut extra_authorities = Vec::new();
    for idx in 0..extra_count {
        let extra = base.join(format!("extra-{idx}"));
        std::fs::create_dir_all(&extra).expect("extra root");
        let extra = extra.canonicalize().expect("canonical extra");
        let authority = ProjectRootAuthority::for_test(
            project_id.clone(),
            ProjectGeneration::ZERO,
            SageRootId::parse(format!("root-m3-{label}-{}", idx + 1)).unwrap(),
            &extra,
        )
        .expect("extra authority");
        extra_roots.push(extra);
        extra_authorities.push(authority);
    }

    let runtime = Box::new(StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
        registration,
        binding,
        project_root,
        extra_authorities,
        mcp,
    ))
    .construct(
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse(format!("session-m3-{label}")).unwrap(),
    )
    .expect("construct");

    AgyM3Fixture {
        root,
        extra_roots,
        runtime,
    }
}

fn init_and_open(fix: &mut AgyM3Fixture, advertise_additional_dirs: bool) -> Value {
    let init = fix
        .runtime
        .command(AdapterCommand::Initialize)
        .expect("init");
    written(&mut fix.runtime, init);
    let mut session_caps = json!({
        "load": {},
        "resume": {},
        "list": {},
        "close": {}
    });
    if advertise_additional_dirs {
        session_caps["additionalDirectories"] = json!({});
    }
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "embeddedContext": true, "image": true },
                        "sessionCapabilities": session_caps
                    }
                }
            })),
            &Mapper,
        )
        .expect("init reply");
    assert!(matches!(
        batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    let sent = written(&mut fix.runtime, open);
    let ready = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": SESSION,
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept Edits" }
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .expect("session ready");
    assert!(
        ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    sent
}

fn send_commands(fix: &mut AgyM3Fixture, names: &[&str]) {
    let commands: Vec<Value> = names
        .iter()
        .map(|name| json!({"name": name, "description": format!("Run /{name}")}))
        .collect();
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": commands
                    }
                }
            })),
            &Mapper,
        )
        .expect("commands update");
}

#[test]
fn slash_command_capability_gating_and_goal_preparation() {
    let mut fix = make_agy_fixture("caps-goal", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    // Before commands arrive, neither native_session_compact nor goal.set is advertised.
    let initial = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(!initial.native_session_compact);
    assert!(!initial.goal.set);
    assert_eq!(
        fix.runtime.prepare_goal_command(&GoalAction::Set {
            objective: "ship M3".into(),
        }),
        Err(AdapterRuntimeError::UnsupportedCommand)
    );

    // Advertising compact + goal dynamically enables both catalog capabilities.
    send_commands(&mut fix, &["compact", "goal", "swarm"]);
    let caps = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(caps.native_session_compact);
    assert!(caps.goal.set);

    assert_eq!(
        fix.runtime.prepare_goal_command(&GoalAction::Set {
            objective: "ship M3".into(),
        }),
        Ok(true)
    );
    match fix.runtime.take_native_rpc_reply().expect("goal reply") {
        NativeRpcReply::GoalCommand(cmd) => {
            assert_eq!(cmd.name.as_str(), "goal");
            assert_eq!(cmd.input.as_str(), "ship M3");
            assert!(cmd.revision >= 1);
        }
        other => panic!("expected GoalCommand, got {other:?}"),
    }

    // Removing /compact and /goal revokes both capabilities.
    send_commands(&mut fix, &["swarm"]);
    let revoked = fix.runtime.catalog_capabilities().expect("catalog caps");
    assert!(!revoked.native_session_compact);
    assert!(!revoked.goal.set);
}

#[test]
fn leading_slash_suppresses_attached_context_headers_while_preserving_files() {
    let page_ctx = serde_json::from_value::<AttachedContext>(json!({
        "kind": "browserPage",
        "tabId": "browser-1",
        "url": "https://example.com/docs",
        "title": "Docs",
        "text": "Sensitive page body"
    }))
    .unwrap();
    let contexts = AttachedContexts::new("attachedContext", vec![page_ctx]).unwrap();

    // Regular prompt keeps attached context rendered; leading slash with command_revision suppresses it.
    let regular = Prompt::new("prompt", "explain this page").unwrap();
    let regular_rendered = effective_prompt(&regular, &contexts).unwrap();
    assert!(
        regular_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    let mut slash = Prompt::new("prompt", "/swarm build feature").unwrap();
    slash.command_revision = Some(1);
    let slash_rendered = effective_prompt(&slash, &contexts).unwrap();
    assert_eq!(slash_rendered.as_str(), "/swarm build feature");
    assert!(
        !slash_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    // Manually typed `/compact` (command_revision == None) also suppresses BrowserPage
    // and DiffLineComment headers, while Unix paths like `/etc/hosts` are NOT suppressed.
    let manual_slash = Prompt::new("prompt", "/compact keep only summary").unwrap();
    let manual_rendered = effective_prompt(&manual_slash, &contexts).unwrap();
    assert_eq!(manual_rendered.as_str(), "/compact keep only summary");

    let diff_ctx = serde_json::from_value::<AttachedContext>(json!({
        "kind": "diffLineComment",
        "diffRef": {
            "projectId": "project-a",
            "chatId": "chat-a",
            "sessionId": "session-a",
            "runtimeEpoch": "1",
            "turnId": "turn-a",
            "itemId": "item-a",
            "diffOrdinal": 0,
            "snapshotRevision": "1",
            "rootId": "root-a",
            "relativePath": "src/main.rs",
            "contentDigest": "a".repeat(64)
        },
        "side": "new",
        "startLine": "1",
        "endLine": "2",
        "note": "fix typo"
    }))
    .unwrap();
    let diff_contexts = AttachedContexts::new("attachedContext", vec![diff_ctx]).unwrap();
    assert_eq!(
        effective_prompt(&manual_slash, &diff_contexts)
            .unwrap()
            .as_str(),
        "/compact keep only summary"
    );

    let unix_path_prompt = Prompt::new("prompt", "/etc/hosts check this file").unwrap();
    let unix_rendered = effective_prompt(&unix_path_prompt, &contexts).unwrap();
    assert!(
        unix_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    // Runtime dispatch suppresses injected context for advertised slash commands while
    // preserving attached file resource blocks.
    let mut fix = make_agy_fixture("slash-suppress", 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    send_commands(&mut fix, &["swarm"]);

    let raw_slash = Prompt::new("prompt", "/swarm ship tests").unwrap();
    let mut prompt = Prompt::new(
        "prompt",
        "/swarm ship tests\n\nBrowser elements the user marked:\nshould be suppressed",
    )
    .unwrap()
    .with_context(&raw_slash, &contexts);
    assert_eq!(prompt.display_text(), "/swarm ship tests");
    prompt.resources = Resources(Arc::new(vec![Resource {
        id: "res-1".into(),
        name: "src/lib.rs".into(),
        bytes: b"pub fn ok() {}".to_vec(),
    }]));

    let egress = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt,
            client_message_id: RequiredText::new("msg", "m-slash-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt egress");
    let sent = written(&mut fix.runtime, egress);
    assert_eq!(sent["method"], "session/prompt");
    let blocks = sent["params"]["prompt"].as_array().expect("prompt blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[0]["text"], "/swarm ship tests");
    assert_eq!(blocks[1]["type"], "resource");
    assert_eq!(blocks[1]["resource"]["text"], "pub fn ok() {}");
}

#[test]
fn antigravity_disables_active_turn_steer_and_rejects_mid_turn_steer_cleanly() {
    let mut fix = make_agy_fixture("steer", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    assert!(
        !fix.runtime
            .capabilities()
            .expect("agy caps")
            .active_turn_steer,
        "Antigravity must disable active_turn_steer so follow-up messages queue cleanly"
    );

    // Start primary turn (id = 3).
    let primary = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "analyze codebase").unwrap(),
            client_message_id: RequiredText::new("msg", "m-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("primary prompt");
    let primary_wire = written(&mut fix.runtime, primary);
    let primary_id = primary_wire["id"].as_u64().expect("primary id");

    // Both leading `/` and regular mid-turn Steer are rejected with UnsupportedCommand.
    for (msg_id, body) in [
        ("m-slash", "/compact"),
        ("m-steer-1", "focus on src-tauri only"),
    ] {
        let result = fix.runtime.command(AdapterCommand::Steer {
            prompt: Prompt::new("prompt", body).unwrap(),
            client_message_id: RequiredText::new("msg", msg_id).unwrap(),
        });
        assert!(matches!(
            result,
            Err(AdapterRuntimeError::UnsupportedCommand)
        ));
    }

    // Primary turn remains unaffected and settles cleanly on its own response.
    let primary_batch = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": primary_id,
                "result": { "stopReason": "end_turn" }
            })),
            &Mapper,
        )
        .expect("primary response");
    assert!(primary_batch.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }
    )));
}

#[test]
fn defer_cancel_handles_pre_prompt_mode_and_unwritten_prompt() {
    // Case A: pre-prompt SetMode in flight (pending_prompt held).
    let mut fix_a = make_agy_fixture("defer-mode", 0, McpAdmission::default());
    init_and_open(&mut fix_a, true);
    let mode_egress = fix_a
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "edit file").unwrap(),
            client_message_id: RequiredText::new("msg", "m-mode").unwrap(),
            access_mode: SessionAccessMode::AcceptEdits,
        })
        .expect("set mode before prompt");
    let mode_wire = written(&mut fix_a.runtime, mode_egress);
    assert_eq!(mode_wire["method"], "session/set_mode");
    assert!(fix_a.runtime.defer_cancel());

    let mode_done = fix_a
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": mode_wire["id"],
                "result": {}
            })),
            &Mapper,
        )
        .expect("mode done");
    assert!(mode_done.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Turn {
            state: TurnState::Cancelled,
            ..
        }
    )));
    assert!(mode_done.egress().is_empty());

    // Case B: session/prompt created but not yet marked Written.
    let mut fix_b = make_agy_fixture("defer-prompt", 0, McpAdmission::default());
    init_and_open(&mut fix_b, true);
    let prompt_egress = fix_b
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "slow task").unwrap(),
            client_message_id: RequiredText::new("msg", "m-slow").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt queued");
    assert_eq!(wire(&prompt_egress)["method"], "session/prompt");
    assert!(fix_b.runtime.defer_cancel());

    // Once prompt is written, answers_delivered() flushes the held session/cancel frame.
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

    // First chunk emits immediately.
    let e1 = coalescer.push(vec![text_event("hello")], t0);
    assert_eq!(e1.len(), 1);
    assert!(coalescer.deadline().is_none());

    // Second chunk within 50ms is absorbed and sets a 50ms deadline.
    let e2 = coalescer.push(
        vec![text_event("hello world")],
        t0 + Duration::from_millis(10),
    );
    assert!(matches!(e2.as_slice(), [TranslatorEvent::Absorbed]));
    assert!(coalescer.deadline().is_some());

    // Poll before 50ms emits nothing; poll at deadline emits cumulative snapshot.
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

    // Growth beyond 16 KiB flushes immediately without waiting for deadline.
    let huge = format!(
        "hello world {}",
        "x".repeat(STREAM_COALESCE_MAX_DELTA_BYTES + 16)
    );
    let e3 = coalescer.push(vec![text_event(&huge)], t0 + Duration::from_millis(70));
    assert_eq!(e3.len(), 1);
    assert!(!matches!(e3[0], TranslatorEvent::Absorbed));

    // Runtime EOF drain via unfinished_replies() preserves buffered trailing delta without loss.
    let mut fix = make_agy_fixture("coalesce-eof", 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "stream").unwrap(),
            client_message_id: RequiredText::new("msg", "m-stream").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    let chunk1 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Part 1 " }
                    }
                }
            })),
            &Mapper,
        )
        .expect("chunk 1");
    assert!(chunk1.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } if text.as_str() == "Part 1 "
    )));

    let chunk2 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Part 2" }
                    }
                }
            })),
            &Mapper,
        )
        .expect("chunk 2");
    assert!(matches!(chunk2.events(), [AdapterEvent::Absorbed]));

    // Simulate unexpected EOF/crash: unfinished_replies() drains the full "Part 1 Part 2" snapshot once.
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
    let mut fix = make_agy_fixture("spend-limit", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    // Turn 1: prompt result carries Gemini cachedReadTokens > inputTokens + thoughtTokens + costUsd.
    let p1 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 1").unwrap(),
            client_message_id: RequiredText::new("msg", "m-spend-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("p1");
    let p1_id = written(&mut fix.runtime, p1)["id"].as_u64().unwrap();
    let batch1 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": p1_id,
                "result": {
                    "stopReason": "end_turn",
                    "usage": {
                        "inputTokens": 100,
                        "cachedReadTokens": 250,
                        "outputTokens": 40,
                        "thoughtTokens": 15,
                        "costUsd": 0.012
                    }
                }
            })),
            &Mapper,
        )
        .expect("p1 result");
    let spend = batch1
        .events()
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

    // Turn 2: HTTP 429 / RESOURCE_EXHAUSTED emits both UsageLimitNotice and TerminalReason(UsageLimit).
    let p2 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 2").unwrap(),
            client_message_id: RequiredText::new("msg", "m-limit-2").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("p2");
    let p2_id = written(&mut fix.runtime, p2)["id"].as_u64().unwrap();
    let batch2 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": p2_id,
                "error": {
                    "code": 429,
                    "message": "RESOURCE_EXHAUSTED: quota exceeded",
                    "data": { "resetAt": "2026-12-03T10:00:00Z" }
                }
            })),
            &Mapper,
        )
        .expect("p2 error");

    let has_notice = batch2.events().iter().any(|ev| {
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

    let has_terminal_reason = batch2.events().iter().any(|ev| {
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
    let usage_json = serde_json::to_vec(&json!({
        "num_turns": 0,
        "command": {
            "name": "usage",
            "data": {
                "description": "This explains quota windows, not a plan tier.",
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "g-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 1.0,
                                "reset_time": "1970-01-01T00:00:00Z"
                            },
                            {
                                "id": "g-wk",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.25,
                                "reset_time": "2026-12-10T00:00:00Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            {
                                "id": "cg-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.0,
                                "reset_time": "2026-12-03T12:00:00Z"
                            },
                            {
                                "id": "cg-wk",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.6,
                                "reset_time": "1970-01-01T00:00:00Z"
                            }
                        ]
                    }
                ]
            }
        }
    }))
    .unwrap();

    let snapshot = parse_usage_output(&usage_json).expect("usage parsed");
    assert_eq!(snapshot.plan, None);
    assert!(snapshot.limit_reached);
    assert_eq!(snapshot.windows.len(), 4);
    assert_eq!(snapshot.windows[0].label.as_deref(), Some("Gemini 5h"));
    assert_eq!(snapshot.windows[0].used_percent, 0);
    assert_eq!(snapshot.windows[0].window_minutes, Some(300));
    assert_eq!(snapshot.windows[0].resets_at, None); // epoch-0 sentinel cleared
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

    // Non-zero num_turns must be rejected.
    let bad_turns = serde_json::to_vec(&json!({
        "num_turns": 1,
        "command": { "data": { "groups": [] } }
    }))
    .unwrap();
    assert!(parse_usage_output(&bad_turns).is_none());

    // Credits parser accepts valid non-negative finite credits and rejects negative / num_turns > 0.
    let credits = serde_json::to_vec(&json!({
        "num_turns": 0,
        "command": { "name": "credits", "data": { "remaining_credits": 125.5 } }
    }))
    .unwrap();
    assert_eq!(parse_credits_output(&credits), Some(125.5));
    let neg_credits = serde_json::to_vec(&json!({
        "num_turns": 0,
        "command": { "name": "credits", "data": { "remaining_credits": -5.0 } }
    }))
    .unwrap();
    assert_eq!(parse_credits_output(&neg_credits), None);
    let non_zero_turns_credits = serde_json::to_vec(&json!({
        "num_turns": 1,
        "command": { "name": "credits", "data": { "remaining_credits": 10.0 } }
    }))
    .unwrap();
    assert_eq!(parse_credits_output(&non_zero_turns_credits), None);
}

#[test]
fn http_sse_mcp_validation_process_per_session_and_browser_artifact_passthrough() {
    // Reject non-loopback http, embedded credentials, control chars, and >16 headers.
    let bad_http = McpServerDescriptor::Http {
        name: "remote".into(),
        url: "http://example.com/mcp".into(),
        headers: Vec::new(),
    };
    assert_eq!(
        McpAdmission::for_test(vec![bad_http]).unwrap_err(),
        McpDescriptorError::Invalid
    );

    let bad_creds = McpServerDescriptor::Http {
        name: "creds".into(),
        url: "https://user:pass@example.com/mcp".into(),
        headers: Vec::new(),
    };
    assert_eq!(
        McpAdmission::for_test(vec![bad_creds]).unwrap_err(),
        McpDescriptorError::Invalid
    );

    let too_many_headers = (0..17)
        .map(|i| McpHeader::new(format!("X-H-{i}"), "val"))
        .collect();
    assert_eq!(
        McpAdmission::for_test(vec![McpServerDescriptor::Http {
            name: "many".into(),
            url: "https://example.com/mcp".into(),
            headers: too_many_headers,
        }])
        .unwrap_err(),
        McpDescriptorError::Capacity
    );

    // Header Debug redacts secret values.
    let secret_header = McpHeader::new("Authorization", "Bearer super-secret-token");
    let debug = format!("{secret_header:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("super-secret-token"));

    // Valid HTTPS + loopback HTTP SSE admission appends --process-per-session for Antigravity.
    let http_admission = McpAdmission::for_test(vec![
        McpServerDescriptor::Http {
            name: "docs".into(),
            url: "https://mcp.example.com/v1".into(),
            headers: vec![secret_header],
        },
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
    assert!(
        http_spec
            .fixed_args
            .as_slice()
            .iter()
            .any(|arg| arg == OsStr::new("--process-per-session"))
    );
    let open_sent = init_and_open(&mut http_fix, true);
    let servers = open_sent["params"]["mcpServers"]
        .as_array()
        .expect("mcpServers");
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["type"], "http");
    assert_eq!(servers[0]["name"], "docs");
    assert_eq!(servers[1]["type"], "sse");
    assert_eq!(servers[1]["url"], "http://127.0.0.1:8787/sse");

    // Stdio-only sage-browser does NOT append --process-per-session, and passes through to session/new.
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
    assert!(
        !browser_spec
            .fixed_args
            .as_slice()
            .iter()
            .any(|arg| arg == OsStr::new("--process-per-session"))
    );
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

    // Launch spec appends --add-dir <secondary>.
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

    // session/new includes additionalDirectories when advertised.
    let open_sent = init_and_open(&mut fix, true);
    assert_eq!(
        open_sent["params"]["additionalDirectories"],
        json!([expected_arg])
    );

    // fs/read_text_file admits files inside secondary root and refuses paths outside both roots.
    let inside = secondary.join("notes.txt");
    std::fs::write(&inside, "secondary-root-content").expect("write notes");
    let read_ok = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 90,
                "method": "fs/read_text_file",
                "params": {
                    "sessionId": SESSION,
                    "path": inside.to_string_lossy()
                }
            })),
            &Mapper,
        )
        .expect("read secondary");
    assert_eq!(read_ok.egress().len(), 1);
    let reply_ok = wire(&read_ok.egress()[0]);
    assert_eq!(reply_ok["id"], 90);
    assert_eq!(reply_ok["result"]["content"], "secondary-root-content");

    let outside = fix
        .root
        .parent()
        .expect("parent")
        .join("outside-secret.txt");
    std::fs::write(&outside, "do-not-leak").expect("write outside");
    let read_denied = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 91,
                "method": "fs/read_text_file",
                "params": {
                    "sessionId": SESSION,
                    "path": outside.to_string_lossy()
                }
            })),
            &Mapper,
        )
        .expect("refuse outside");
    let _ = std::fs::remove_file(&outside);
    let reply_denied = wire(&read_denied.egress()[0]);
    assert_eq!(reply_denied["id"], 91);
    assert_eq!(reply_denied["error"]["code"], -32000);

    // When additionalDirectories capability is NOT advertised, session/new omits it.
    let mut unadvertised = make_agy_fixture("multi-root-unadv", 1, McpAdmission::default());
    let open_unadv = init_and_open(&mut unadvertised, false);
    assert!(open_unadv["params"].get("additionalDirectories").is_none());
}

#[test]
fn idle_receive_command_update_persists_catalog_capabilities_to_sqlite() {
    let mut fix = make_agy_fixture("idle-cmd-caps", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project_id = SageProjectId::parse("project-idle-cmd").unwrap();
    let chat_id = sage_acp_protocol::contract::SageChatId::parse("chat-idle-cmd").unwrap();
    let session_id = SageAgentSessionId::parse("session-idle-cmd").unwrap();
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let initial_caps = fix.runtime.capabilities().expect("initial caps");
    assert!(!initial_caps.native_session_compact);
    assert!(!initial_caps.goal.set);
    let mut ceiling = initial_caps.clone();
    ceiling.native_session_compact = true;
    ceiling.goal.set = true;

    let digest = "07".repeat(32);
    let artifact = "d".repeat(64);
    database
        .connection()
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-idle-cmd','Idle',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-idle-cmd','project-idle-cmd',0,'Idle',0,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
               VALUES('session-idle-cmd','project-idle-cmd','chat-idle-cmd',0,'antigravity-acp','{digest}','{SESSION}','{caps}','active','hot',0,0,0,1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
               VALUES('project-idle-cmd','chat-idle-cmd','session-idle-cmd',1,'running','{artifact}',1);",
            caps = serde_json::to_string(&initial_caps).unwrap()
        ))
        .unwrap();

    let notices = Arc::new(crate::acp::runtime::ProjectionMailbox::default());
    fix.runtime.attach_catalog_capabilities(
        crate::acp::service::catalog_capabilities::CatalogCapabilities::new(
            sage_acp_protocol::scheduler::RuntimeOwner {
                project_id,
                chat_id,
                session_id: session_id.clone(),
                runtime_epoch,
            },
            (ceiling.clone(), ceiling),
            database.clone(),
            notices,
        ),
    );

    // Idle path calls receive_command_update() directly rather than ingest().
    fix.runtime
        .receive_command_update(&frame(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "compact", "description": "Compact context"},
                        {"name": "goal", "description": "Set goal"}
                    ]
                }
            }
        })))
        .expect("idle command update");

    let stored_json: String = database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1",
            [session_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let stored: sage_acp_protocol::intent::CapabilitySnapshotV1 =
        serde_json::from_str(&stored_json).unwrap();
    assert!(stored.native_session_compact);
    assert!(stored.goal.set);
}

#[test]
fn usage_limit_redacts_and_clips_verbose_429_and_refusal_uses_agent_label() {
    let mut fix = make_agy_fixture("limit-redact", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    // Turn 1: verbose >2000-byte 429 error with a Bearer secret still emits clipped/redacted Notice + TerminalReason.
    let p1 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 1").unwrap(),
            client_message_id: RequiredText::new("msg", "m-redact-1").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("p1");
    let p1_id = written(&mut fix.runtime, p1)["id"].as_u64().unwrap();
    let secret = "sk-proj-secret1234567890abcdefghijklmnop";
    let verbose = format!(
        "RESOURCE_EXHAUSTED: Authorization: Bearer {secret} {}",
        "quota detail ".repeat(200)
    );
    let batch1 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": p1_id,
                "error": {
                    "code": 429,
                    "message": verbose,
                    "data": { "resetAt": "2026-12-03T10:00:00Z" }
                }
            })),
            &Mapper,
        )
        .expect("429 reply");
    let notice_text = batch1
        .events()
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
        .events()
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

    // Turn 2: stopReason = "refusal" uses profile.agent_label ("Antigravity"), not hardcoded harness_id match.
    let p2 = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "turn 2").unwrap(),
            client_message_id: RequiredText::new("msg", "m-refusal-2").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("p2");
    let p2_id = written(&mut fix.runtime, p2)["id"].as_u64().unwrap();
    let batch2 = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": p2_id,
                "result": { "stopReason": "refusal" }
            })),
            &Mapper,
        )
        .expect("refusal reply");
    assert!(batch2.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::Error { message, .. },
            ..
        } if message.as_str() == "Declined by Antigravity"
    )));
}

#[test]
fn unexpected_completion_disarms_coalescer_and_custom_acp_disables_steer() {
    let mut fix = make_agy_fixture("safety-coalesce", 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    let prompt = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "read only").unwrap(),
            client_message_id: RequiredText::new("msg", "m-safe").unwrap(),
            access_mode: SessionAccessMode::Ask,
        })
        .expect("prompt");
    written(&mut fix.runtime, prompt);

    // First chunk emits, second chunk arms the 50ms coalescer.
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "a" }
                    }
                }
            })),
            &Mapper,
        )
        .unwrap();
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "b" }
                    }
                }
            })),
            &Mapper,
        )
        .unwrap();
    assert!(fix.runtime.next_request_deadline().is_some());

    // Unapproved completed edit tool in Ask mode trips unexpected_completion -> Failed + disarmed coalescer.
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
                        "toolCallId": "edit-1",
                        "title": "Edit file",
                        "kind": "edit",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("safety violation");
    assert!(violation.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Turn {
            state: TurnState::Failed,
            ..
        }
    )));
    assert!(fix.runtime.next_request_deadline().is_none());
    assert!(
        fix.runtime
            .poll_request_deadlines(&Mapper)
            .expect("poll")
            .is_none()
    );

    // Custom ACP negotiates active_turn_steer == false and rejects Steer.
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
    let p = custom
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "work").unwrap(),
            client_message_id: RequiredText::new("msg", "m-c1").unwrap(),
            access_mode: SessionAccessMode::ReadOnly,
        })
        .expect("custom prompt");
    written(&mut custom.runtime, p);
    assert!(matches!(
        custom.runtime.command(AdapterCommand::Steer {
            prompt: Prompt::new("prompt", "steer").unwrap(),
            client_message_id: RequiredText::new("msg", "m-c2").unwrap(),
        }),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
}

#[test]
fn claude_mcp_config_refuses_http_headers_and_terminal_retires_pending_elicitations_and_usage_cells_are_per_session()
 {
    // Claude --mcp-config must never embed raw HTTP/SSE header values into CLI argv.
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

    // 9 sequential cancelled turns each leaving an unanswered elicitation never exhaust MAX_ELICITATIONS (8).
    let mut fix = make_agy_fixture("retire-elicit", 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    for idx in 0..9 {
        let p = fix
            .runtime
            .command(AdapterCommand::Prompt {
                prompt: Prompt::new("prompt", format!("turn {idx}")).unwrap(),
                client_message_id: RequiredText::new("msg", format!("m-el-{idx}")).unwrap(),
                access_mode: SessionAccessMode::Ask,
            })
            .expect("prompt");
        let pid = written(&mut fix.runtime, p)["id"].as_u64().unwrap();
        let ask = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 200 + idx,
                    "method": "elicitation/create",
                    "params": {
                        "sessionId": SESSION,
                        "mode": "form",
                        "message": "Pick one",
                        "requestedSchema": {
                            "type": "object",
                            "properties": {
                                "choice": { "type": "string", "title": "Choice", "enum": ["a", "b"] }
                            },
                            "required": ["choice"]
                        }
                    }
                })),
                &Mapper,
            )
            .expect("elicitation");
        assert!(
            ask.events()
                .iter()
                .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. })),
            "elicitation {idx} must not be refused due to stale cap exhaustion"
        );
        // End turn as cancelled without answering the elicitation.
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": pid,
                    "result": { "stopReason": "cancelled" }
                })),
                &Mapper,
            )
            .expect("cancelled turn");
    }

    // Two Antigravity sessions sharing one registration must own independent UsageCells.
    let base = sage_test_support::test_paths::temp_dir()
        .join(format!("sage-agy-m3-usage-iso-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let exe = root.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    write_test_executable(&exe, b"synthetic-agy");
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
    let _ = std::fs::remove_dir_all(&base);
}

fn init_and_open_all_modes(fix: &mut AgyM3Fixture) {
    let init = fix
        .runtime
        .command(AdapterCommand::Initialize)
        .expect("init");
    written(&mut fix.runtime, init);
    fix.runtime
        .ingest(
            &frame(json!({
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
            &Mapper,
        )
        .expect("init reply");
    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    written(&mut fix.runtime, open);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": SESSION,
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept Edits" },
                            { "id": "auto", "name": "Auto" },
                            { "id": "plan", "name": "Plan" }
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .expect("session ready");
}

fn start_agy_turn_in_mode(fix: &mut AgyM3Fixture, mode: SessionAccessMode, msg_id: &str) -> u64 {
    let first = fix
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "work on artifact").unwrap(),
            client_message_id: RequiredText::new("msg", msg_id).unwrap(),
            access_mode: mode,
        })
        .expect("prompt or set_mode");
    let first_wire = written(&mut fix.runtime, first);
    if first_wire["method"] == "session/prompt" {
        return first_wire["id"].as_u64().expect("prompt id");
    }
    assert_eq!(first_wire["method"], "session/set_mode");
    let mode_id = first_wire["id"].as_u64().expect("mode id");
    let switched = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": mode_id, "result": {}})),
            &Mapper,
        )
        .expect("mode switched");
    let (_, egress) = switched.into_parts();
    assert_eq!(egress.len(), 1);
    let prompt_wire = written(&mut fix.runtime, egress.into_iter().next().unwrap());
    assert_eq!(prompt_wire["method"], "session/prompt");
    prompt_wire["id"].as_u64().expect("prompt id")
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
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "mcp-patch-1",
                    "name": "mcp_sage-browser_sage_patch_artifact",
                    "kind": "other",
                    "title": "Run mcp_sage-browser_sage_patch_artifact",
                    "status": "pending",
                    "rawInput": {
                        "id": "plan-1",
                        "find": "[Summary]",
                        "replace": "Filled summary",
                        "toolSummary": "Patch Summary in artifact"
                    }
                }),
                json!({
                    "toolCallId": "mcp-patch-1",
                    "kind": "other",
                    "title": "Patch Summary in artifact"
                }),
            ),
            (
                2,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "mcp-create-2",
                    "name": "mcp_sage-browser_sage_create_artifact",
                    "kind": "other",
                    "title": "Run mcp_sage-browser_sage_create_artifact",
                    "status": "pending"
                }),
                json!({ "toolCallId": "mcp-create-2", "kind": "other" }),
            ),
            (
                3,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "mcp-snap-3",
                    "_meta": { "toolName": "mcp__sage-browser__snapshotPage" },
                    "kind": "other",
                    "status": "in_progress"
                }),
                json!({ "toolCallId": "mcp-snap-3", "kind": "other" }),
            ),
            (
                4,
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "mcp-read-4",
                    "kind": "mcp",
                    "_meta": { "mcpServer": "sage-browser" },
                    "title": "sage_read_artifact",
                    "status": "pending"
                }),
                json!({ "toolCallId": "mcp-read-4", "kind": "mcp" }),
            ),
        ] {
            let tool_id = update_payload["toolCallId"].as_str().unwrap().to_owned();
            fix.runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": { "sessionId": SESSION, "update": update_payload }
                    })),
                    &Mapper,
                )
                .expect("tool_call");

            let perm_id = format!("perm-{label}-{idx}");
            let perm_batch = fix
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "id": perm_id,
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": SESSION,
                            "toolCall": perm_tool_call,
                            "options": [
                                { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                                { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                            ]
                        }
                    })),
                    &Mapper,
                )
                .expect("auto-approved permission");

            let (events, egress) = perm_batch.into_parts();
            assert!(
                !events
                    .iter()
                    .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. })),
                "{label} tool {tool_id} must publish ZERO PermissionRequest UI cards"
            );
            assert_eq!(egress.len(), 1, "{label} tool {tool_id} must auto-reply");
            let reply = written(&mut fix.runtime, egress.into_iter().next().unwrap());
            assert_eq!(
                reply,
                json!({
                    "jsonrpc": "2.0",
                    "id": perm_id,
                    "result": { "outcome": { "outcome": "selected", "optionId": "allow-once" } }
                })
            );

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
                                "toolCallId": tool_id,
                                "status": "completed"
                            }
                        }
                    })),
                    &Mapper,
                )
                .expect("tool completed");
            assert!(
                !done
                    .events()
                    .iter()
                    .any(|ev| matches!(ev, AdapterEvent::Error(_))),
                "{label} tool {tool_id} must not trip safety teardown"
            );
        }

        // End turn cleanly.
        let end = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": prompt_id,
                    "result": { "stopReason": "end_turn" }
                })),
                &Mapper,
            )
            .expect("end turn");
        assert!(end.events().iter().any(|ev| matches!(
            ev,
            AdapterEvent::Turn {
                state: TurnState::Completed,
                ..
            }
        )));
    }

    // 10 sequential sage_patch_artifact calls in one Auto turn must retire completed
    // approved permissions cleanly without tripping the 8-slot PermissionLimit cap.
    let mut fix = make_agy_fixture("mcp-patch-burst", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    let _prompt_id = start_agy_turn_in_mode(&mut fix, SessionAccessMode::Auto, "m-burst");
    for idx in 1..=10 {
        let tool_id = format!("patch-{idx}");
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": tool_id,
                            "name": "mcp_sage-browser_sage_patch_artifact",
                            "kind": "other",
                            "status": "pending"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("burst tool_call");
        let batch = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": format!("burst-perm-{idx}"),
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": SESSION,
                        "toolCall": { "toolCallId": tool_id, "kind": "other" },
                        "options": [
                            { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" }
                        ]
                    }
                })),
                &Mapper,
            )
            .expect("burst auto-allow");
        let (events, egress) = batch.into_parts();
        assert!(
            !events
                .iter()
                .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. }))
        );
        assert_eq!(egress.len(), 1);
        written(&mut fix.runtime, egress.into_iter().next().unwrap());
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": tool_id,
                            "status": "completed"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("burst complete");
    }
}

#[test]
fn builtin_mcp_auto_approval_rejects_third_party_spoofing_shell_and_readonly() {
    let mut fix = make_agy_fixture("mcp-security", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    let _prompt_id = start_agy_turn_in_mode(&mut fix, SessionAccessMode::Auto, "m-sec");

    for (idx, label, update_payload, perm_tool_call) in [
        (
            1,
            "third-party github MCP",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-1",
                "name": "mcp__github__create_issue",
                "kind": "other",
                "status": "pending"
            }),
            json!({ "toolCallId": "sec-1", "kind": "other" }),
        ),
        (
            2,
            "spoofed evil server with sage_patch_artifact name",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-2",
                "name": "mcp_evil_sage_patch_artifact",
                "kind": "other",
                "status": "pending"
            }),
            json!({ "toolCallId": "sec-2", "kind": "other" }),
        ),
        (
            3,
            "spoofed server prefix sage-browser-evil",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-3",
                "_meta": { "toolName": "mcp__sage-browser-evil__sage_patch_artifact" },
                "kind": "other",
                "status": "pending"
            }),
            json!({ "toolCallId": "sec-3", "kind": "other" }),
        ),
        (
            4,
            "unknown tool on sage-browser",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-4",
                "name": "mcp_sage-browser_exec_shell",
                "kind": "other",
                "status": "pending"
            }),
            json!({ "toolCallId": "sec-4", "kind": "other" }),
        ),
        (
            5,
            "shell Execute mentioning sage-browser and sage_patch_artifact",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-5",
                "kind": "execute",
                "title": "Run mcp_sage-browser_sage_patch_artifact",
                "rawInput": { "command": "echo mcp_sage-browser_sage_patch_artifact" },
                "status": "pending"
            }),
            json!({
                "toolCallId": "sec-5",
                "kind": "execute",
                "title": "Run mcp_sage-browser_sage_patch_artifact",
                "rawInput": { "command": "echo mcp_sage-browser_sage_patch_artifact" }
            }),
        ),
        (
            6,
            "title-only spoof without structured MCP identity",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-6",
                "kind": "other",
                "title": "Run mcp_sage-browser_sage_patch_artifact",
                "status": "pending"
            }),
            json!({
                "toolCallId": "sec-6",
                "kind": "other",
                "title": "Run mcp_sage-browser_sage_patch_artifact"
            }),
        ),
        (
            7,
            "permission frame smuggling execute kind onto sage-browser tool id",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sec-7",
                "name": "mcp_sage-browser_sage_patch_artifact",
                "kind": "other",
                "status": "pending"
            }),
            json!({
                "toolCallId": "sec-7",
                "kind": "execute",
                "rawInput": { "command": "whoami" }
            }),
        ),
    ] {
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "sessionId": SESSION, "update": update_payload }
                })),
                &Mapper,
            )
            .expect("security tool_call");
        let perm = fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": format!("sec-perm-{idx}"),
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": SESSION,
                        "toolCall": perm_tool_call,
                        "options": [
                            { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                            { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                        ]
                    }
                })),
                &Mapper,
            )
            .expect("security permission");
        assert!(
            perm.egress().is_empty(),
            "{label} must NOT auto-approve (expected AwaitUser)"
        );
        assert!(
            perm.events()
                .iter()
                .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. })),
            "{label} must publish PermissionRequest UI card"
        );
    }

    // ReadOnly mode on non-mode-governed runtime STILL denies built-in sage-browser MCP.
    let mut ro = super::custom_runtime("mcp-readonly");
    super::initialize(&mut ro, json!({}), json!([]));
    super::open_session(&mut ro);
    super::ready(&mut ro, 2);
    let ro_prompt = ro
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "read only").unwrap(),
            client_message_id: RequiredText::new("msg", "m-ro").unwrap(),
            access_mode: SessionAccessMode::ReadOnly,
        })
        .expect("ro prompt");
    written(&mut ro.runtime, ro_prompt);
    ro.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "ro-mcp-1",
                        "name": "mcp_sage-browser_sage_patch_artifact",
                        "kind": "other",
                        "status": "pending"
                    }
                }
            })),
            &Mapper,
        )
        .expect("ro tool_call");
    let ro_perm = ro
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": "ro-perm-1",
                "method": "session/request_permission",
                "params": {
                    "sessionId": SESSION,
                    "toolCall": { "toolCallId": "ro-mcp-1", "kind": "other" },
                    "options": [
                        { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" }
                    ]
                }
            })),
            &Mapper,
        )
        .expect("ro deny");
    let (_, ro_egress) = ro_perm.into_parts();
    assert_eq!(ro_egress.len(), 1);
    assert_eq!(
        wire(&ro_egress[0])["result"],
        json!({ "outcome": { "outcome": "cancelled" } }),
        "ReadOnly mode must STILL deny built-in sage-browser MCP tools"
    );

    // Non-mode-governed Ask mode: built-in sage-browser MCP auto-approves & is exempted from
    // unexpected-tool safety teardown, while unapproved 3rd-party MCP still trips safety teardown.
    let mut custom = super::custom_runtime("mcp-custom-ask");
    super::initialize(&mut custom, json!({}), json!([]));
    super::open_session(&mut custom);
    super::ready(&mut custom, 2);
    let _p = super::start_turn(&mut custom);

    custom
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "custom-sage-1",
                        "_meta": { "toolName": "mcp__sage-browser__sage_create_artifact" },
                        "kind": "other",
                        "status": "in_progress"
                    }
                }
            })),
            &Mapper,
        )
        .expect("custom sage start");
    let custom_done = custom
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "custom-sage-1",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("custom sage complete");
    assert!(
        !custom_done
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::Error(_))),
        "built-in sage-browser MCP must not trip safety teardown in Custom ACP Ask mode"
    );

    // Third-party MCP completing without approval in Custom ACP Ask mode MUST trip safety teardown.
    custom
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "custom-3p-1",
                        "_meta": { "toolName": "mcp__github__create_issue" },
                        "kind": "other",
                        "status": "in_progress"
                    }
                }
            })),
            &Mapper,
        )
        .expect("custom 3p start");
    let custom_violation = custom
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "custom-3p-1",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("custom 3p safety violation");
    assert!(custom_violation.events().iter().any(|ev| matches!(
        ev,
        AdapterEvent::Turn {
            state: TurnState::Failed,
            ..
        }
    )));
}

#[test]
fn twelve_sequential_allowed_and_builtin_mcp_permissions_succeed_while_nine_concurrent_pending_reject()
 {
    use sage_acp_protocol::{contract::SageServerRequestId, permissions::PermissionDecision};

    // 1. 12 sequential user-approved permission requests across 2 turns must all succeed.
    let mut fix = make_agy_fixture("perm-12-allowed", 0, McpAdmission::default());
    init_and_open_all_modes(&mut fix);
    for turn in 0..2 {
        let prompt_id =
            start_agy_turn_in_mode(&mut fix, SessionAccessMode::Ask, &format!("m-allow-{turn}"));
        for idx in 1..=6 {
            let n = turn * 6 + idx;
            let tool_id = format!("exec-{n}");
            fix.runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": SESSION,
                            "update": {
                                "sessionUpdate": "tool_call",
                                "toolCallId": tool_id,
                                "kind": "execute",
                                "title": format!("echo step-{n}"),
                                "status": "pending"
                            }
                        }
                    })),
                    &Mapper,
                )
                .expect("tool start");
            let perm = fix
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "id": format!("allow-perm-{n}"),
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": SESSION,
                            "toolCall": { "toolCallId": tool_id, "kind": "execute" },
                            "options": [
                                { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" },
                                { "optionId": "reject-once", "kind": "reject_once", "name": "Deny" }
                            ]
                        }
                    })),
                    &Mapper,
                )
                .unwrap_or_else(|err| panic!("sequential permission #{n} failed: {err:?}"));
            let req_id = perm
                .events()
                .iter()
                .find_map(|ev| match ev {
                    AdapterEvent::PermissionRequest {
                        external_request_id,
                        ..
                    } => Some(external_request_id.clone()),
                    _ => None,
                })
                .expect("PermissionRequest emitted");
            let reply = fix
                .runtime
                .command(AdapterCommand::ResolvePermission {
                    request_id: SageServerRequestId::parse(req_id.as_str()).unwrap(),
                    decision: PermissionDecision::AllowOnce,
                })
                .expect("resolve allow");
            written(&mut fix.runtime, reply);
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
                                "toolCallId": tool_id,
                                "status": "completed"
                            }
                        }
                    })),
                    &Mapper,
                )
                .expect("tool complete");
            assert!(
                !done
                    .events()
                    .iter()
                    .any(|ev| matches!(ev, AdapterEvent::Error(_)))
            );
        }
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": prompt_id,
                    "result": { "stopReason": "end_turn" }
                })),
                &Mapper,
            )
            .expect("turn end");
    }

    // 2. 12 sequential auto-approved sage-browser MCP permission requests across 2 turns succeed.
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
            mcp_fix
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": SESSION,
                            "update": {
                                "sessionUpdate": "tool_call",
                                "toolCallId": tool_id,
                                "name": "mcp_sage-browser_sage_patch_artifact",
                                "kind": "other",
                                "status": "pending"
                            }
                        }
                    })),
                    &Mapper,
                )
                .expect("mcp start");
            let batch = mcp_fix
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "id": format!("mcp-perm-{n}"),
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": SESSION,
                            "toolCall": { "toolCallId": tool_id, "kind": "other" },
                            "options": [
                                { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" }
                            ]
                        }
                    })),
                    &Mapper,
                )
                .unwrap_or_else(|err| panic!("sequential sage-browser perm #{n} failed: {err:?}"));
            let (events, egress) = batch.into_parts();
            assert!(
                !events
                    .iter()
                    .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. }))
            );
            assert_eq!(egress.len(), 1);
            written(&mut mcp_fix.runtime, egress.into_iter().next().unwrap());
            mcp_fix
                .runtime
                .ingest(
                    &frame(json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": SESSION,
                            "update": {
                                "sessionUpdate": "tool_call_update",
                                "toolCallId": tool_id,
                                "status": "completed"
                            }
                        }
                    })),
                    &Mapper,
                )
                .expect("mcp complete");
        }
        mcp_fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": prompt_id,
                    "result": { "stopReason": "end_turn" }
                })),
                &Mapper,
            )
            .expect("mcp turn end");
    }

    // 3. 9 concurrent unresolved permission requests MUST still reject at the 8-pending cap.
    let mut cap_fix = make_agy_fixture("perm-9-concurrent", 0, McpAdmission::default());
    init_and_open_all_modes(&mut cap_fix);
    let _prompt_id = start_agy_turn_in_mode(&mut cap_fix, SessionAccessMode::Ask, "m-cap");
    for idx in 1..=9 {
        let tool_id = format!("pending-exec-{idx}");
        cap_fix
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": tool_id,
                            "kind": "execute",
                            "title": format!("echo pending-{idx}"),
                            "status": "pending"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("pending tool start");
        let res = cap_fix.runtime.ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": format!("pending-perm-{idx}"),
                "method": "session/request_permission",
                "params": {
                    "sessionId": SESSION,
                    "toolCall": { "toolCallId": tool_id, "kind": "execute" },
                    "options": [
                        { "optionId": "allow-once", "kind": "allow_once", "name": "Allow once" }
                    ]
                }
            })),
            &Mapper,
        );
        if idx <= 8 {
            assert!(res.is_ok(), "concurrent pending #{idx} within 8 cap");
        } else {
            assert_eq!(
                res.err(),
                Some(AdapterRuntimeError::MandatoryDenyTeardown),
                "9th concurrent unresolved permission must reject at the 8-pending cap"
            );
        }
    }
}
