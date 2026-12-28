use sage_acp_core::NoResources;
use sage_acp_protocol::{
    intent::{MAX_PLAN_ENTRIES, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_binding_codex::{
    AdapterError, CodexAdapter, IncomingEvent, IngressDisposition, IngressError,
    normalize_transcript_item,
};
use serde_json::{Value, json};

mod support;
use support::{live_adapter, turn_frame};

fn ingest(adapter: &mut CodexAdapter, frame: &Value) -> Result<IngressDisposition, AdapterError> {
    adapter.ingest(&serde_json::to_vec(frame).unwrap(), &NoResources)
}

fn events(adapter: &mut CodexAdapter, frame: &Value) -> Vec<IncomingEvent> {
    let IngressDisposition::Events(events) = ingest(adapter, frame).unwrap() else {
        panic!("{frame} must produce events");
    };
    events
}

fn turn_completed() -> Value {
    turn_frame(
        "turn/completed",
        &json!({"turn":{"id":"turn-par04","status":"completed"}}),
    )
}

#[test]
fn drifted_optional_frames_never_end_a_live_session() {
    let mut adapter = live_adapter();
    let spawn = json!({"item":{"type":"subAgentActivity","id":"sub-1","agentThreadId":"child-1",
        "agentPath":"/root/worker","kind":"started"}});
    ingest(&mut adapter, &turn_frame("item/completed", &spawn)).unwrap();

    for (method, params) in [
        ("remoteControl/status/changed", json!({})),
        ("thread/sample/textDelta", json!({"delta":"abc"})),
        ("thread/status/changed", json!({"status":"active"})),
        (
            "thread/status/changed",
            json!({"status":{"type":"active","activeFlags":[{"flag":"x"}]}}),
        ),
        (
            "mcpServer/startupStatus/updated",
            json!({"name":"sage-browser","status":"failed","failureReason":"timeout"}),
        ),
        (
            "mcpServer/oauthLogin/completed",
            json!({"name":"gh","success":false,"error":{"code":500},"loginId":42}),
        ),
        ("mcpServer/oauthLogin/completed", json!({"name":"gh"})),
        (
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"v2":true}}),
        ),
        ("item/reasoning/summaryPartAdded", json!({"itemId":"r-1"})),
        ("turn/plan/updated", json!({"plan":"none"})),
        (
            "turn/plan/updated",
            json!({"plan":vec![json!({"step":"s","status":"pending"}); MAX_PLAN_ENTRIES + 5]}),
        ),
        ("turn/plan/updated", json!({"plan":["bad"]})),
        (
            "thread/settings/updated",
            json!({"threadSettings":{"model":"gpt-5","effort":{"level":"high"}}}),
        ),
        ("thread/settings/updated", json!({})),
        ("thread/name/updated", json!({"threadName":123})),
        ("hook/started", json!({})),
        (
            "hook/completed",
            json!({"run":{"id":"h1","eventName":"preToolUse","displayOrder":0,
                "status":"timedOut","startedAt":"iso","entries":[1]}}),
        ),
        (
            "item/mcpToolCall/progress",
            json!({"itemId":"m-1","message":{"pct":50}}),
        ),
        (
            "windows/worldWritableWarning",
            json!({"samplePaths":[123],"extraCount":"two","failedScan":"no"}),
        ),
        ("model/verification", json!({"verifications":"cyber"})),
        ("item/completed", json!({"threadId":"child-1"})),
        (
            "item/completed",
            json!({"threadId":"child-1","item":{"type":"userMessage","id":"cu-1","content":"bad"}}),
        ),
        ("turn/completed", json!({"threadId":"child-1"})),
        (
            "item/started",
            json!({"item":{"type":"commandExecution","id":"cmd-1","status":"queued",
                "aggregatedOutput":{"chunks":[]}}}),
        ),
    ] {
        let result = ingest(&mut adapter, &turn_frame(method, &params));
        assert!(result.is_ok(), "{method} {params}: {result:?}");
    }

    let done = events(&mut adapter, &turn_completed());
    assert!(
        matches!(
            done.as_slice(),
            [
                IncomingEvent::Item {
                    payload: NormalizedPayload::PlanEntries { entries },
                    ..
                },
                IncomingEvent::Turn {
                    state: TurnState::Completed,
                    ..
                },
            ] if entries.as_slice().len() == MAX_PLAN_ENTRIES
        ),
        "{done:?}"
    );
}

#[test]
fn a_model_page_skips_entries_it_cannot_read() {
    let mut adapter = live_adapter();
    adapter.models(10, None).unwrap();
    let catalog = json!({"id":10,"result":{"nextCursor":99,"data":[
        "not-an-object",
        {"id":"missing-display-name"},
        {"id":"gpt-live","displayName":"GPT Live","isDefault":true,"defaultReasoningEffort":"",
            "supportedReasoningEfforts":[
                "non-object-effort",
                {"reasoningEffort":"high","description":{"rich":true}}
            ]}
    ]}});
    let events = events(&mut adapter, &catalog);
    let [
        IncomingEvent::Models {
            models,
            next_cursor: None,
        },
    ] = events.as_slice()
    else {
        panic!("one page of models, got {events:?}");
    };
    let [model] = models.as_slice() else {
        panic!("one readable model, got {models:?}");
    };
    assert_eq!(model.id.as_str(), "gpt-live");
    assert_eq!(model.default_effort, None);
    assert_eq!(model.supported_efforts.len(), 1);
    assert_eq!(model.supported_efforts[0].id.as_str(), "high");
}

#[test]
fn transcript_items_with_missing_or_unknown_fields_still_become_rows() {
    let row = |item: Value, lifecycle| {
        normalize_transcript_item(item.as_object().unwrap(), lifecycle, &NoResources)
            .unwrap()
            .unwrap()
    };
    let (sleep, ..) = row(json!({"type":"sleep","id":"s1"}), ItemLifecycle::Completed);
    assert!(matches!(
        sleep,
        NormalizedPayload::ToolCall { label, .. } if label.as_str() == "Waited"
    ));
    let summary = json!(["part one", {"type":"summary_text","text":"part two"}, 42]);
    let (thought, ..) = row(
        json!({"type":"reasoning","id":"r1","summary":summary}),
        ItemLifecycle::Completed,
    );
    assert!(matches!(
        thought,
        NormalizedPayload::ThoughtSummary { summary, .. }
            if summary.as_str() == "part one\n\npart two"
    ));
    for (lifecycle, state) in [
        (ItemLifecycle::Started, ToolState::InProgress),
        (ItemLifecycle::Completed, ToolState::Failed),
    ] {
        let command =
            json!({"type":"commandExecution","id":"c1","command":"echo hi","status":"queued"});
        assert_eq!(row(command, lifecycle).1, Some(state));
    }
}

#[test]
fn malformed_or_foreign_frames_that_carry_authority_fail_closed() {
    let mut adapter = live_adapter();
    assert!(matches!(
        adapter.ingest(b"{not-json", &NoResources),
        Err(AdapterError::Ingress(IngressError::Malformed))
    ));
    for frame in [
        json!({"method":"turn/started"}),
        json!({"result":{}}),
        turn_frame("serverRequest/resolved", &json!({})),
        json!({"id":"b1","method":"item/tool/call","params":{
            "threadId":"thread-par04","turnId":"turn-par04","callId":"c1",
            "tool":"sage_browse","arguments":{"url":"https://evil.example/"}
        }}),
        turn_frame(
            "turn/completed",
            &json!({"turn":{"id":"turn-par04","status":"futureUnknown"}}),
        ),
        turn_frame("error", &json!({"error":{"message":"boom"}})),
        turn_frame("item/completed", &json!({})),
        turn_frame(
            "item/completed",
            &json!({"item":{"type":"fileChange","id":"f1","status":"completed","changes":[]}}),
        ),
    ] {
        let result = ingest(&mut adapter, &frame);
        assert!(
            matches!(result, Err(AdapterError::Ingress(IngressError::Malformed))),
            "{frame}: {result:?}"
        );
    }
    for (method, params) in [
        (
            "hook/started",
            json!({"threadId":"foreign","run":{"id":"h1","eventName":"preToolUse","status":"running"}}),
        ),
        (
            "thread/settings/updated",
            json!({"threadId":"foreign","threadSettings":{"model":"gpt-5"}}),
        ),
        (
            "thread/name/updated",
            json!({"threadId":"foreign","threadName":"hijack"}),
        ),
        (
            "mcpServer/oauthLogin/completed",
            json!({"threadId":"foreign","name":"gh","success":true}),
        ),
        (
            "item/mcpToolCall/progress",
            json!({"turnId":"foreign","itemId":"m1","message":"x"}),
        ),
    ] {
        let result = ingest(&mut adapter, &turn_frame(method, &params));
        assert!(
            matches!(result, Err(AdapterError::Ingress(IngressError::Identity))),
            "{method}: {result:?}"
        );
    }
}

#[test]
fn a_generated_image_shows_once_it_exists_and_a_failure_is_named() {
    let mut adapter = live_adapter();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let mut image = |method: &str, extra: Value| {
        let mut item = json!({"type":"imageGeneration"});
        let fields = item.as_object_mut().unwrap();
        fields.extend(extra.as_object().unwrap().clone());
        events(&mut adapter, &turn_frame(method, &json!({"item":item})))
    };
    let empty = image(
        "item/started",
        json!({"id":"img-1","status":"inProgress","result":""}),
    );
    assert!(empty.is_empty(), "{empty:?}");
    let started = image(
        "item/started",
        json!({"id":"img-2","status":"inProgress","result":png}),
    );
    assert!(matches!(
        &started[0],
        IncomingEvent::Item { lifecycle, payload: NormalizedPayload::Image { .. }, .. }
            if !lifecycle.is_terminal()
    ));
    let saved_elsewhere = image(
        "item/completed",
        json!({"id":"img-2","status":"completed","savedPath":"/outside/gen.png","result":png}),
    );
    assert!(matches!(
        saved_elsewhere[0],
        IncomingEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::Image { .. },
            ..
        }
    ));
    let failed = image(
        "item/completed",
        json!({"id":"img-3","status":"completed","failure":"content policy violation"}),
    );
    assert!(matches!(
        &failed[0],
        IncomingEvent::Item {
            tool_state: Some(ToolState::Failed),
            payload: NormalizedPayload::ToolCall { label, .. },
            ..
        } if label.as_str() == "Image generation failed"
    ));
}

#[test]
fn zero_characters_never_end_a_session_or_reach_shown_text() {
    let mut adapter = live_adapter();
    let command = |status: &str, output: &str| {
        json!({"item":{"type":"commandExecution","id":"cmd","command":"ls","status":status,
            "aggregatedOutput":output}})
    };
    let output = "a\0b T\0O\0K\0E\0N\0=\0a\0b\0c\0d\0 file\0ghp_abcdefghijklmnopqrstuvwxyz0123456789\0x c\0 \0 \0d\0\n";
    for (method, params, shown) in [
        ("item/started", command("inProgress", ""), ""),
        (
            "item/commandExecution/outputDelta",
            json!({"itemId":"cmd","delta":output}),
            "a b [redacted] file [redacted] x c  d",
        ),
        (
            "item/completed",
            command("completed", output),
            "a b [redacted] file [redacted] x c  d",
        ),
        (
            "item/agentMessage/delta",
            json!({"itemId":"msg","delta":"do\0ne"}),
            r"do\u{1}ne",
        ),
        (
            "item/completed",
            json!({"item":{"type":"agentMessage","id":"msg","text":"do\0ne"}}),
            "do ne",
        ),
        (
            "error",
            json!({"error":{"message":"bro\0ken"},"willRetry":true}),
            "bro ken",
        ),
        (
            "turn/completed",
            json!({"turn":{"id":"turn-par04","status":"failed","error":{"message":"bro\0ken"}}}),
            "bro ken",
        ),
    ] {
        let events = format!("{:?}", events(&mut adapter, &turn_frame(method, &params)));
        assert!(events.contains(shown), "{method}: {events}");
        assert!(!events.contains("\\0"), "{method}: {events}");
    }

    let row = normalize_transcript_item(
        command("completed", output)["item"].as_object().unwrap(),
        ItemLifecycle::Completed,
        &NoResources,
    );
    let row = format!("{row:?}");
    assert!(row.contains(" file [redacted] x"), "{row}");
}
