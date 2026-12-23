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

    let mut idle = ready();
    let busy = feed(
        &mut idle,
        json!({"type":"auth_status","isAuthenticating":true,"error":"ignored while authenticating"}),
    );
    assert!(notices(&busy).is_empty());

    let warned = feed(
        &mut idle,
        json!({"type":"auth_status","isAuthenticating":false,"error":"Run claude auth login"}),
    );
    assert_eq!(
        notices(&warned),
        [(SessionNoticeLevel::Warning, "Run claude auth login".into())]
    );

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
        sage_acp_core::test_support::prompt_command("hi", "turn-init-diag", SessionAccessMode::Ask),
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

#[test]
fn latest_claude_code_tools_classify_and_preserve_mcp_and_input_fields() {
    let mut runtime = prompted();
    let events = feed(
        &mut runtime,
        json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": {
                "id": "m-latest-tools",
                "content": [
                    {"type": "tool_use", "id": "t-ls", "name": "LS", "input": {"path": "/w/src"}},
                    {"type": "tool_use", "id": "t-nb", "name": "NotebookRead", "input": {"notebook_path": "/w/nb.ipynb"}},
                    {"type": "tool_use", "id": "t-out", "name": "BashOutput", "input": {"bash_id": "sh-9"}},
                    {"type": "tool_use", "id": "t-kill", "name": "KillShell", "input": {"shell_id": "sh-9"}},
                    {"type": "tool_use", "id": "t-todo", "name": "TodoRead", "input": {}},
                    {"type": "tool_use", "id": "t-fetch", "name": "WebFetch", "input": {"url": "https://example.com/docs"}},
                    {"type": "tool_use", "id": "t-mcp1", "name": "mcp__linear__list_issues", "input": {"team": "ENG"}},
                    {"type": "mcp_tool_use", "id": "t-mcp2", "server_name": "github", "name": "get_pr", "input": {"number": 42}}
                ]
            }
        }),
    );
    let rows: Vec<_> = events
        .into_iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        label,
                        input_summary,
                        execution,
                        ..
                    },
                ..
            } => Some((
                category,
                label.as_str().to_owned(),
                input_summary.map(|s| s.as_str().to_owned()),
                execution.mcp_server.map(|s| s.as_str().to_owned()),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 8, "{rows:?}");
    assert_eq!(rows[0].0, ToolCategory::List);
    assert!(rows[0].1.starts_with("List "));
    assert_eq!(rows[1].0, ToolCategory::Read);
    assert_eq!(rows[2].0, ToolCategory::Read);
    assert_eq!(rows[2].1, "Read task output sh-9");
    assert_eq!(rows[3].0, ToolCategory::Execute);
    assert_eq!(rows[3].1, "Stop task sh-9");
    assert_eq!(rows[4].0, ToolCategory::Read);
    assert_eq!(rows[5].0, ToolCategory::Fetch);
    assert_eq!(rows[5].2.as_deref(), Some("https://example.com/docs"));
    assert_eq!(rows[6].0, ToolCategory::Mcp);
    assert_eq!(rows[6].1, "list_issues");
    assert_eq!(rows[6].3.as_deref(), Some("linear"));
    assert!(rows[6].2.as_deref().is_some_and(|s| s.contains("ENG")));
    assert_eq!(rows[7].0, ToolCategory::Mcp);
    assert_eq!(rows[7].1, "get_pr");
    assert_eq!(rows[7].3.as_deref(), Some("github"));
    assert!(rows[7].2.as_deref().is_some_and(|s| s.contains("42")));
}

#[test]
fn a_mode_claudes_own_settings_switch_off_is_not_offered() {
    use sage_acp_protocol::access_mode::SessionAccessMode::{Auto, FullAccess};
    let forbidden = |effective| {
        crate::sdk::probe::modes_forbidden_by(&serde_json::json!({ "effective": effective }))
    };
    let both = serde_json::json!({
        "permissions": {"disableBypassPermissionsMode": "disable", "disableAutoMode": "disable"}
    });
    assert_eq!(forbidden(both), [FullAccess, Auto]);
    assert_eq!(
        forbidden(serde_json::json!({"disableAutoMode": "disable"})),
        [Auto]
    );
    assert!(forbidden(serde_json::json!({"permissions": {"defaultMode": "auto"}})).is_empty());
}
