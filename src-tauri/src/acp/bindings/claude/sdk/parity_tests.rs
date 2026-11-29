//! End-to-end parity tests for direct `ClaudeSdkRuntime` translation of the
//! five Claude Code stream-json parity fixes (without ACP JSON middleman).

use super::*;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    intent::{
        ToolCategory,
        session_event::{SessionNoticeLevel, SessionScopedEvent},
    },
    lifecycle::{ToolState, TurnState, TurnTerminalReason},
};

fn terminal_reasons(events: &[AdapterEvent]) -> Vec<(TurnTerminalReason, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::TerminalReason {
                reason, message, ..
            } => Some((*reason, message.as_ref().map(|m| m.as_str().to_owned()))),
            _ => None,
        })
        .collect()
}

fn turn_states(events: &[AdapterEvent]) -> Vec<TurnState> {
    events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::Turn { state, .. } => Some(*state),
            _ => None,
        })
        .collect()
}

fn notices(events: &[AdapterEvent]) -> Vec<(SessionNoticeLevel, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::Session {
                event: SessionScopedEvent::Notice(notice),
                ..
            } => Some((notice.level, notice.text.as_str().to_owned())),
            _ => None,
        })
        .collect()
}

#[test]
fn max_turns_and_max_tokens_and_refusal_end_with_explicit_terminal_reasons() {
    for (result_frame, expected_fragment) in [
        (
            json!({"type":"result","subtype":"error_max_turns","is_error":false,"num_turns":5,"usage":{}}),
            "maximum turn limit (5 turns)",
        ),
        (
            json!({"type":"result","subtype":"error_max_turns","is_error":true,"errors":[],"usage":{}}),
            "maximum turn limit",
        ),
        (
            json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"max_tokens","usage":{}}),
            "maximum output limit",
        ),
        (
            json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"refusal","usage":{}}),
            "declined to continue",
        ),
        (
            json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"prompt_too_long","usage":{}}),
            "maximum context length",
        ),
    ] {
        let mut runtime = prompted();
        let events = feed(&mut runtime, result_frame);
        let reasons = terminal_reasons(&events);
        assert_eq!(reasons.len(), 1, "{events:?}");
        assert_eq!(reasons[0].0, TurnTerminalReason::Other);
        let msg = reasons[0].1.as_deref().expect("non-empty terminal message");
        assert!(msg.contains(expected_fragment), "got: {msg}");
        assert_eq!(
            turn_states(&events),
            [TurnState::Running, TurnState::Failed]
        );
    }
}

#[test]
fn approval_card_surfaces_decision_reason_blocked_path_and_non_redundant_description() {
    let mut runtime = prompted();
    let input = json!({"file_path":"/w/secrets/api.key","old_string":"a","new_string":"b"});
    feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
            {"type":"tool_use","id":"t1","name":"Edit","input":input}
        ]}}),
    );
    let asked = feed(
        &mut runtime,
        json!({"type":"control_request","request_id":"cli-1","request":{
            "subtype":"can_use_tool",
            "tool_name":"Edit",
            "tool_use_id":"t1",
            "input":input,
            "decision_reason":"Path is outside the allowed write directories",
            "blocked_path":"/w/secrets/api.key",
            "description":"Update service key configuration"
        }}),
    );
    let reason = asked
        .iter()
        .find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                payload: NormalizedPayload::PermissionRequest { reason, .. },
                ..
            } => reason.as_ref().map(|r| r.as_str().to_owned()),
            _ => None,
        })
        .expect("reason must be present");
    assert!(
        reason.contains("Path is outside the allowed write directories"),
        "{reason}"
    );
    assert!(reason.contains("Blocked path: secrets/api.key"), "{reason}");
    assert!(
        reason.contains("Update service key configuration"),
        "{reason}"
    );
}

#[test]
fn approval_card_suppresses_redundant_basename_or_redacted_description() {
    let mut runtime = prompted();
    let input = json!({"file_path":"/w/README.md","content":"hi"});
    let asked = feed(
        &mut runtime,
        json!({"type":"control_request","request_id":"cli-2","request":{
            "subtype":"can_use_tool",
            "tool_name":"Write",
            "tool_use_id":"t2",
            "input":input,
            "description":"README.md"
        }}),
    );
    let reason = asked.iter().find_map(|event| match event {
        AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest { reason, .. },
            ..
        } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(reason, Some(None));
}

#[test]
fn auth_failures_and_auth_status_map_to_sign_in_required_and_idle_warning() {
    for (error_code, expected_msg) in [
        ("oauth_org_not_allowed", "organization does not allow OAuth"),
        ("account_on_hold", "account is on hold"),
    ] {
        let mut runtime = prompted();
        feed(
            &mut runtime,
            json!({"type":"assistant","parent_tool_use_id":null,"error":error_code,
                "message":{"id":"synthetic","content":[]}}),
        );
        let err = runtime.ingest(
            &frame(json!({"type":"result","subtype":"success","is_error":true,"usage":{}})),
            &Mapper,
        );
        assert!(matches!(err, Err(AdapterRuntimeError::SignInRequired)));
        let detail = runtime.refusal_detail().expect("refusal detail");
        assert!(
            detail
                .message()
                .expect("detail message")
                .contains(expected_msg),
            "{:?}",
            detail.message()
        );
    }

    // Active-turn `auth_status` error immediately triggers `SignInRequired`.
    let mut runtime = prompted();
    let err = runtime.ingest(
        &frame(
            json!({"type":"auth_status","isAuthenticating":false,"error":"OAuth session expired"}),
        ),
        &Mapper,
    );
    assert!(matches!(err, Err(AdapterRuntimeError::SignInRequired)));
    assert!(
        runtime
            .refusal_detail()
            .expect("detail")
            .message()
            .expect("detail message")
            .contains("OAuth session expired")
    );

    // Authenticating heartbeat is ignored even with leftover text.
    let mut idle = ready();
    let busy = feed(
        &mut idle,
        json!({"type":"auth_status","isAuthenticating":true,"error":"ignored while authenticating"}),
    );
    assert!(notices(&busy).is_empty());

    // Idle non-authenticating `auth_status` error surfaces a warning notice.
    let warned = feed(
        &mut idle,
        json!({"type":"auth_status","isAuthenticating":false,"error":"Run claude auth login"}),
    );
    assert_eq!(
        notices(&warned),
        [(SessionNoticeLevel::Warning, "Run claude auth login".into())]
    );

    // Pending NewSession + auth_status triggers SignInRequired.
    let mut opening = super::runtime();
    let initialize = send(&mut opening, AdapterCommand::Initialize);
    reply(
        &mut opening,
        &initialize,
        json!({"commands":[],"current_permission_mode":"default"}),
    );
    send(
        &mut opening,
        AdapterCommand::NewSession {
            native_root: "/w".into(),
            model: None,
        },
    );
    let err = opening.ingest(
        &frame(json!({"type":"auth_status","isAuthenticating":false,"error":"Org disabled OAuth"})),
        &Mapper,
    );
    assert!(matches!(err, Err(AdapterRuntimeError::SignInRequired)));
}

#[test]
fn newer_claude_tools_project_structured_categories_and_titles() {
    let mut runtime = prompted();
    let calls = json!([
        {"type":"tool_use","id":"c1","name":"TaskStop","input":{"task_id":"bg-42"}},
        {"type":"tool_use","id":"c2","name":"Monitor","input":{"description":"dev server logs","command":"tail -f dev.log"}},
        {"type":"tool_use","id":"c3","name":"EnterPlanMode","input":{}},
        {"type":"tool_use","id":"c4","name":"EnterWorktree","input":{"name":"feat-auth"}},
        {"type":"tool_use","id":"c5","name":"ExitWorktree","input":{"action":"keep"}},
        {"type":"tool_use","id":"c6","name":"Skill","input":{"skill":"review","args":"--strict"}},
        {"type":"tool_use","id":"c7","name":"ToolSearch","input":{"query":"select:ExitPlanMode"}},
        {"type":"tool_use","id":"c8","name":"TaskCreate","input":{"subject":"Refactor bridge"}}
    ]);
    let events = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":calls}}),
    );
    let items: Vec<(ToolCategory, String)> = events
        .into_iter()
        .filter_map(|event| match event {
            AdapterEvent::Item {
                tool_state: Some(ToolState::InProgress),
                payload:
                    NormalizedPayload::ToolCall {
                        category, label, ..
                    },
                ..
            } => Some((category, label.as_str().to_owned())),
            _ => None,
        })
        .collect();
    assert_eq!(
        items,
        [
            (ToolCategory::Execute, "Stop task bg-42".into()),
            (ToolCategory::Execute, "Monitor dev server logs".into()),
            (ToolCategory::SwitchMode, "Enter plan mode".into()),
            (ToolCategory::SwitchMode, "Enter worktree feat-auth".into()),
            (ToolCategory::SwitchMode, "Exit worktree (keep)".into()),
            (ToolCategory::Extension, "Run skill review".into()),
            (
                ToolCategory::Search,
                "Tool search select:ExitPlanMode".into()
            ),
        ],
        "TaskCreate contributes to Plan rather than opening a tool row"
    );
}

#[test]
fn system_init_surfaces_failed_mcp_servers_needs_auth_and_plugin_errors_as_notices() {
    let mut runtime = ready();
    send(
        &mut runtime,
        AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "hi").unwrap(),
            client_message_id: RequiredText::new("client", "turn-init-diag").unwrap(),
            access_mode: SessionAccessMode::Ask,
        },
    );
    let events = feed(
        &mut runtime,
        json!({
            "type": "system",
            "subtype": "init",
            "session_id": "s",
            "mcp_servers": [
                {"name": "linear", "status": "failed"},
                {"name": "github", "status": "needs-auth"},
                {"name": "postgres", "status": "connected"}
            ],
            "plugin_errors": [
                {"name": "acme-plugin", "error": "missing manifest"}
            ]
        }),
    );
    let got = notices(&events);
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(
        got.iter()
            .all(|(lvl, _)| *lvl == SessionNoticeLevel::Warning)
    );
    assert!(got[0].1.contains("linear") && got[0].1.contains("failed"));
    assert!(got[1].1.contains("github") && got[1].1.contains("needs sign-in"));
    assert!(got[2].1.contains("acme-plugin") && got[2].1.contains("missing manifest"));
}
