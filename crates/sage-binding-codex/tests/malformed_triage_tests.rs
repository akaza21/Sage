//! Black-box wire-decoding contract tests for WS-2-lite `IngressError::Malformed` triage.
//!
//! Observable contracts locked in:
//! 1. Tier-B wire drift (ignored notifications, additive/malformed optional metadata,
//!    notices, hooks, MCP progress, plan, settings, session title, child-thread updates,
//!    and command status/output anomalies) degrades safely without tearing down an active
//!    session or preventing turn completion.
//! 2. Model catalog and item presentation/runtime-row decoders skip malformed entries or
//!    fall back to safe defaults instead of failing the session.
//! 3. Tier-A security, wire-correlation, frame-envelope, and identity invariants remain
//!    strictly fail-closed (`IngressError::Malformed` or `IngressError::Identity`).

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_acp_core::{InstalledHarness, NoResources, Prompt};
use sage_acp_protocol::{
    codex_protocol::PINNED_CODEX_VERSION,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_binding_codex::{
    AdapterError, CodexAdapter, IncomingEvent, IngressDisposition, IngressError,
    admit_discovered_codex_with_config_dir, normalize_transcript_item,
    startup_codex_binding_registration,
};
use serde_json::{Value, json};

fn live_adapter() -> CodexAdapter {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("sage-codex-triage-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).expect("temp dir");
    #[cfg(windows)]
    let exe = {
        let pkg = dir.join("node_modules/@openai/codex");
        fs::create_dir_all(&pkg).expect("pkg dir");
        fs::write(pkg.join("package.json"), br#"{"name":"@openai/codex"}"#).expect("pkg json");
        let path = dir.join("codex.cmd");
        sage_test_support::test_executable::write(
            &path,
            format!("@echo off\r\necho codex-cli {PINNED_CODEX_VERSION}\r\n"),
        )
        .expect("cmd fixture");
        path
    };
    #[cfg(not(windows))]
    let exe = {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("codex");
        sage_test_support::test_executable::write(
            &path,
            format!("#!/bin/sh\necho codex-cli {PINNED_CODEX_VERSION}\n"),
        )
        .expect("sh fixture");
        let mut perms = fs::metadata(&path).expect("meta").permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&path, perms).expect("chmod");
        path
    };

    let reg = startup_codex_binding_registration();
    assert!(admit_discovered_codex_with_config_dir(
        &reg,
        Some(InstalledHarness {
            id: "codex",
            executable: exe,
            version: None,
        }),
        None,
    ));
    let binding = reg.refresh().expect("admitted binding");
    let _ = fs::remove_dir_all(&dir);

    let mut adapter = CodexAdapter::from_admitted_binding(
        &binding,
        RuntimeEpoch::new(1).expect("epoch"),
        SageAgentSessionId::parse("triage-session").expect("session"),
    );
    adapter.initialize(1).expect("init req");
    let init_resp = json!({
        "id": 1,
        "result": {
            "userAgent": format!("sage/{PINNED_CODEX_VERSION} (Windows 10.0; x86_64) unknown"),
            "codexHome": if cfg!(windows) { r"C:\codex-home" } else { "/tmp/codex-home" }
        }
    });
    adapter
        .ingest(&serde_json::to_vec(&init_resp).unwrap(), &NoResources)
        .expect("init ok");
    let root = adapter
        .project_root(if cfg!(windows) {
            r"C:\repo".into()
        } else {
            "/repo".into()
        })
        .expect("root");
    adapter.start(2, &root, None).expect("start req");
    adapter
        .ingest(
            br#"{"id":2,"result":{"thread":{"id":"thread-1"}}}"#,
            &NoResources,
        )
        .expect("thread bound");
    adapter
}

fn start_turn(adapter: &mut CodexAdapter) {
    let prompt = Prompt::new("prompt", "verify resilience").expect("prompt");
    let client = RequiredText::new("client", "client-triage").expect("client");
    adapter.prompt(3, &prompt, &client).expect("prompt req");
    let started = json!({
        "method": "turn/started",
        "params": { "threadId": "thread-1", "turn": { "id": "turn-1", "status": "inProgress" } }
    });
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &NoResources)
        .expect("turn started");
}

#[test]
fn tier_b_wire_drift_never_tears_down_live_session() {
    let mut adapter = live_adapter();
    start_turn(&mut adapter);

    // Bind a child thread so child-thread notifications exercise child_thread.rs.
    let spawn = json!({
        "method": "item/completed",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": {
                "type": "subAgentActivity",
                "id": "sub-1",
                "agentThreadId": "child-1",
                "agentPath": "/root/worker",
                "kind": "started"
            }
        }
    });
    adapter
        .ingest(&serde_json::to_vec(&spawn).unwrap(), &NoResources)
        .expect("bind child");

    let tolerant_cases: &[(&str, Value)] = &[
        (
            "remoteControl missing fields",
            json!({"method":"remoteControl/status/changed","params":{}}),
        ),
        (
            "codex 0.177.3 additive sample textDelta",
            json!({"method":"thread/sample/textDelta","params":{"delta":"abc"}}),
        ),
        (
            "codex 0.177.3 additive search partial",
            json!({"method":"thread/search/partial","params":{"results":[]}}),
        ),
        (
            "thread status non-object",
            json!({"method":"thread/status/changed","params":{"threadId":"thread-1","status":"active"}}),
        ),
        (
            "thread status unknown activeFlags shape",
            json!({"method":"thread/status/changed","params":{"threadId":"thread-1","status":{"type":"active","activeFlags":[{"flag":"x"}]}}}),
        ),
        (
            "mcp startup future failureReason on sage-browser",
            json!({"method":"mcpServer/startupStatus/updated","params":{"threadId":"thread-1","name":"sage-browser","status":"failed","failureReason":"timeout"}}),
        ),
        (
            "mcp oauth non-string error object",
            json!({"method":"mcpServer/oauthLogin/completed","params":{"name":"gh","success":false,"error":{"code":500},"loginId":42}}),
        ),
        (
            "mcp oauth missing success",
            json!({"method":"mcpServer/oauthLogin/completed","params":{"name":"gh"}}),
        ),
        (
            "tokenUsage drifted shape",
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"thread-1","turnId":"turn-1","tokenUsage":{"v2":true}}}),
        ),
        (
            "summaryPartAdded missing summaryIndex",
            json!({"method":"item/reasoning/summaryPartAdded","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"r-1"}}),
        ),
        (
            "plan missing array",
            json!({"method":"turn/plan/updated","params":{"threadId":"thread-1","turnId":"turn-1","plan":"none"}}),
        ),
        (
            "plan oversized truncates cleanly",
            json!({"method":"turn/plan/updated","params":{"threadId":"thread-1","turnId":"turn-1","plan":vec![json!({"step":"s","status":"pending"}); sage_acp_protocol::intent::MAX_PLAN_ENTRIES + 5]}}),
        ),
        (
            "plan non-object entry",
            json!({"method":"turn/plan/updated","params":{"threadId":"thread-1","turnId":"turn-1","plan":["bad"]}}),
        ),
        (
            "thread settings bad effort",
            json!({"method":"thread/settings/updated","params":{"threadId":"thread-1","threadSettings":{"model":"gpt-5","effort":{"level":"high"}}}}),
        ),
        (
            "thread settings missing object",
            json!({"method":"thread/settings/updated","params":{"threadId":"thread-1"}}),
        ),
        (
            "thread name additive key",
            json!({"method":"thread/name/updated","params":{"threadId":"thread-1","threadName":"Renamed","source":"auto"}}),
        ),
        (
            "thread name non-string",
            json!({"method":"thread/name/updated","params":{"threadId":"thread-1","threadName":123}}),
        ),
        (
            "hook missing run",
            json!({"method":"hook/started","params":{"threadId":"thread-1","turnId":"turn-1"}}),
        ),
        (
            "hook unknown status and drifted timestamps",
            json!({"method":"hook/completed","params":{"threadId":"thread-1","turnId":"turn-1","run":{"id":"h1","eventName":"preToolUse","displayOrder":0,"status":"timedOut","startedAt":"iso","entries":[1]}}}),
        ),
        (
            "mcp progress non-string message",
            json!({"method":"item/mcpToolCall/progress","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"m-1","message":{"pct":50}}}),
        ),
        (
            "notice worldWritable bad types",
            json!({"method":"windows/worldWritableWarning","params":{"samplePaths":[123],"extraCount":"two","failedScan":"no"}}),
        ),
        (
            "notice model verification bad list",
            json!({"method":"model/verification","params":{"threadId":"thread-1","turnId":"turn-1","verifications":"cyber"}}),
        ),
        (
            "child item missing item object",
            json!({"method":"item/completed","params":{"threadId":"child-1","turnId":"ct-1"}}),
        ),
        (
            "child userMessage malformed content",
            json!({"method":"item/completed","params":{"threadId":"child-1","turnId":"ct-1","item":{"type":"userMessage","id":"cu-1","content":"bad"}}}),
        ),
        (
            "child turn completed missing turn",
            json!({"method":"turn/completed","params":{"threadId":"child-1"}}),
        ),
        (
            "commandExecution unknown status and bad aggregatedOutput",
            json!({"method":"item/started","params":{"threadId":"thread-1","turnId":"turn-1","item":{"type":"commandExecution","id":"cmd-1","status":"queued","aggregatedOutput":{"chunks":[]}}}}),
        ),
    ];

    for (label, frame) in tolerant_cases {
        let result = adapter.ingest(&serde_json::to_vec(frame).unwrap(), &NoResources);
        assert!(result.is_ok(), "{label} must not fail session: {result:?}");
    }

    // Prove the active turn is still alive: stream a delta and complete the turn.
    let delta = json!({
        "method": "item/agentMessage/delta",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "itemId": "msg-1", "delta": "still alive" }
    });
    assert!(matches!(
        adapter.ingest(&serde_json::to_vec(&delta).unwrap(), &NoResources),
        Ok(IngressDisposition::Events(_))
    ));
    let done = json!({
        "method": "turn/completed",
        "params": { "threadId": "thread-1", "turn": { "id": "turn-1", "status": "completed" } }
    });
    let IngressDisposition::Events(done_events) = adapter
        .ingest(&serde_json::to_vec(&done).unwrap(), &NoResources)
        .expect("turn completed")
    else {
        panic!("expected completion events");
    };
    assert!(
        matches!(
            done_events.as_slice(),
            [
                IncomingEvent::Item {
                    payload: NormalizedPayload::PlanEntries { entries },
                    ..
                },
                IncomingEvent::Turn {
                    state: TurnState::Completed,
                    ..
                },
            ] if entries.as_slice().len() == sage_acp_protocol::intent::MAX_PLAN_ENTRIES
        ),
        "unexpected completion events: {done_events:?}"
    );
}

#[test]
fn optional_catalog_and_presentation_fields_skip_or_fallback_safely() {
    let mut adapter = live_adapter();
    adapter.models(10, None).expect("models req");
    let catalog = json!({
        "id": 10,
        "result": {
            "data": [
                "not-an-object",
                {"id": "missing-display-name"},
                {
                    "id": "gpt-live",
                    "displayName": "GPT Live",
                    "isDefault": true,
                    "defaultReasoningEffort": "",
                    "supportedReasoningEfforts": [
                        "non-object-effort",
                        {"reasoningEffort": "high", "description": {"rich": true}}
                    ]
                }
            ],
            "nextCursor": 99
        }
    });
    let IngressDisposition::Events(events) = adapter
        .ingest(&serde_json::to_vec(&catalog).unwrap(), &NoResources)
        .expect("tolerant catalog page")
    else {
        panic!("expected models event");
    };
    let [
        IncomingEvent::Models {
            models,
            next_cursor,
        },
    ] = events.as_slice()
    else {
        panic!("expected single Models event, got {events:?}");
    };
    assert_eq!(next_cursor, &None);
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id.as_str(), "gpt-live");
    assert_eq!(models[0].default_effort, None);
    assert_eq!(models[0].supported_efforts.len(), 1);
    assert_eq!(models[0].supported_efforts[0].id.as_str(), "high");
    assert_eq!(models[0].supported_efforts[0].description, "");

    // Presentation / runtime-row fallbacks via public normalize_transcript_item.
    let sleep_no_ms = json!({"type": "sleep", "id": "s1"});
    let (payload, _, _) = normalize_transcript_item(
        sleep_no_ms.as_object().unwrap(),
        ItemLifecycle::Completed,
        &NoResources,
    )
    .expect("sleep fallback")
    .expect("sleep row");
    assert!(matches!(
        payload,
        NormalizedPayload::ToolCall { label, .. } if label.as_str() == "Waited"
    ));

    let reasoning_mixed = json!({
        "type": "reasoning",
        "id": "r1",
        "summary": ["part one", {"type": "summary_text", "text": "part two"}, 42]
    });
    let (payload, _, _) = normalize_transcript_item(
        reasoning_mixed.as_object().unwrap(),
        ItemLifecycle::Completed,
        &NoResources,
    )
    .expect("reasoning fallback")
    .expect("reasoning row");
    assert!(matches!(
        payload,
        NormalizedPayload::ThoughtSummary { summary, .. } if summary.as_str() == "part one\n\npart two"
    ));

    let unknown_tool_status = json!({
        "type": "commandExecution",
        "id": "c1",
        "command": "echo hi",
        "status": "queued"
    });
    let (_, tool_state, _) = normalize_transcript_item(
        unknown_tool_status.as_object().unwrap(),
        ItemLifecycle::Started,
        &NoResources,
    )
    .expect("command fallback")
    .expect("command row");
    assert_eq!(tool_state, Some(ToolState::InProgress));
    let (_, completed_tool_state, _) = normalize_transcript_item(
        unknown_tool_status.as_object().unwrap(),
        ItemLifecycle::Completed,
        &NoResources,
    )
    .expect("completed command fallback")
    .expect("completed command row");
    assert_eq!(completed_tool_state, Some(ToolState::Failed));
}

#[test]
fn tier_a_security_correlation_and_identity_invariants_remain_fail_closed() {
    let mut adapter = live_adapter();
    start_turn(&mut adapter);

    let malformed_cases: &[(&str, Vec<u8>)] = &[
        ("invalid json syntax", b"{not-json".to_vec()),
        ("missing params object", serde_json::to_vec(&json!({"method":"turn/started"})).unwrap()),
        ("response missing id", serde_json::to_vec(&json!({"result":{}})).unwrap()),
        ("serverRequest/resolved missing requestId", serde_json::to_vec(&json!({"method":"serverRequest/resolved","params":{"threadId":"thread-1"}})).unwrap()),
        ("sage_browse non-loopback url", serde_json::to_vec(&json!({"id":"b1","method":"item/tool/call","params":{"threadId":"thread-1","turnId":"turn-1","callId":"c1","tool":"sage_browse","arguments":{"url":"https://evil.example/"}}})).unwrap()),
        ("turn/completed unknown status", serde_json::to_vec(&json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"futureUnknown"}}})).unwrap()),
        ("error missing willRetry", serde_json::to_vec(&json!({"method":"error","params":{"threadId":"thread-1","turnId":"turn-1","error":{"message":"boom"}}})).unwrap()),
        ("item/completed missing item object", serde_json::to_vec(&json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1"}})).unwrap()),
        ("fileChange empty changes", serde_json::to_vec(&json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{"type":"fileChange","id":"f1","status":"completed","changes":[]}}})).unwrap()),
    ];

    for (label, raw) in malformed_cases {
        assert!(
            matches!(
                adapter.ingest(raw, &NoResources),
                Err(AdapterError::Ingress(IngressError::Malformed))
            ),
            "{label} must fail closed as Malformed"
        );
    }

    let foreign_cases: &[(&str, Value)] = &[
        (
            "foreign thread on hook",
            json!({"method":"hook/started","params":{"threadId":"thread-foreign","run":{"id":"h1","eventName":"preToolUse","status":"running"}}}),
        ),
        (
            "foreign thread on settings",
            json!({"method":"thread/settings/updated","params":{"threadId":"thread-foreign","threadSettings":{"model":"gpt-5"}}}),
        ),
        (
            "foreign thread on title",
            json!({"method":"thread/name/updated","params":{"threadId":"thread-foreign","threadName":"hijack"}}),
        ),
        (
            "foreign thread on oauth",
            json!({"method":"mcpServer/oauthLogin/completed","params":{"name":"gh","success":true,"threadId":"thread-foreign"}}),
        ),
        (
            "foreign turn on mcp progress",
            json!({"method":"item/mcpToolCall/progress","params":{"threadId":"thread-1","turnId":"turn-foreign","itemId":"m1","message":"x"}}),
        ),
    ];

    for (label, frame) in foreign_cases {
        assert!(
            matches!(
                adapter.ingest(&serde_json::to_vec(frame).unwrap(), &NoResources),
                Err(AdapterError::Ingress(IngressError::Identity))
            ),
            "{label} must fail closed as Identity"
        );
    }
}

#[test]
fn image_generation_handles_failure_started_raw_base64_and_unmapped_saved_path_fallback() {
    let mut adapter = live_adapter();
    start_turn(&mut adapter);
    // 1x1 transparent PNG in raw base64 (no `data:` prefix).
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    // 1. Empty result on item/started must not go terminal or fail.
    let empty_start = json!({
        "method": "item/started",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": { "type": "imageGeneration", "id": "img-1", "status": "inProgress", "result": "" }
        }
    });
    let out = adapter
        .ingest(&serde_json::to_vec(&empty_start).unwrap(), &NoResources)
        .expect("empty result on started");
    assert!(matches!(out, IngressDisposition::Events(ref evs) if evs.is_empty()));

    // 2. Valid raw base64 on item/started stays non-terminal so completion does not conflict.
    let raw_start = json!({
        "method": "item/started",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": { "type": "imageGeneration", "id": "img-2", "status": "inProgress", "result": png_b64 }
        }
    });
    let out = adapter
        .ingest(&serde_json::to_vec(&raw_start).unwrap(), &NoResources)
        .expect("raw base64 on started");
    assert!(matches!(
        out,
        IngressDisposition::Events(ref evs)
            if matches!(
                evs.first(),
                Some(IncomingEvent::Item { lifecycle, payload: NormalizedPayload::Image { .. }, .. })
                    if !lifecycle.is_terminal()
            )
    ));

    // 3. Unmapped savedPath (outside workspace -> NoResources returns Err) falls back to `result`.
    let fallback_done = json!({
        "method": "item/completed",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": {
                "type": "imageGeneration",
                "id": "img-2",
                "status": "completed",
                "savedPath": "/outside/workspace/gen.png",
                "result": png_b64
            }
        }
    });
    let out = adapter
        .ingest(&serde_json::to_vec(&fallback_done).unwrap(), &NoResources)
        .expect("fallback to result on unmapped savedPath");
    assert!(matches!(
        out,
        IngressDisposition::Events(ref evs)
            if matches!(
                evs.first(),
                Some(IncomingEvent::Item {
                    lifecycle: ItemLifecycle::Completed,
                    payload: NormalizedPayload::Image { .. },
                    ..
                })
            )
    ));

    // 4. `failure` forces ToolState::Failed even when `status` is not "failed".
    let failed_item = json!({
        "method": "item/completed",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "item": {
                "type": "imageGeneration",
                "id": "img-3",
                "status": "completed",
                "failure": "content policy violation"
            }
        }
    });
    let out = adapter
        .ingest(&serde_json::to_vec(&failed_item).unwrap(), &NoResources)
        .expect("failure item");
    assert!(matches!(
        out,
        IngressDisposition::Events(ref evs)
            if matches!(
                evs.first(),
                Some(IncomingEvent::Item {
                    tool_state: Some(ToolState::Failed),
                    payload: NormalizedPayload::ToolCall { label, .. },
                    ..
                }) if label.as_str() == "Image generation failed"
            )
    ));
}
