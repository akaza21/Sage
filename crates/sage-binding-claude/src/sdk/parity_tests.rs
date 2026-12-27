use super::*;
use sage_acp_protocol::{
    intent::{
        ToolCategory,
        session_event::{SessionNoticeLevel, SessionScopedEvent},
    },
    lifecycle::{TurnState, TurnTerminalReason},
};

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
fn a_turn_claude_code_cuts_short_fails_and_says_why() {
    let result = |subtype: &str, detail: &str, value: Value| {
        let mut result = finished();
        result["subtype"] = json!(subtype);
        result["is_error"] = json!(subtype != "success");
        result[detail] = value;
        result
    };
    let context = result(
        "error_during_execution",
        "terminal_reason",
        json!("prompt_too_long"),
    );
    let mut unchecked = result("success", "errors", json!(["Could not check: Task"]));
    unchecked["is_error"] = json!(true);
    unchecked["result"] = json!("The answer of the turn");
    for (frame, expected) in [
        (unchecked, "Could not check: Task"),
        (
            result("error_max_turns", "num_turns", json!(5)),
            "maximum turn limit (5 turns)",
        ),
        (
            result("error_max_turns", "errors", json!([])),
            "maximum turn limit",
        ),
        (
            result("success", "stop_reason", json!("max_tokens")),
            "maximum output limit",
        ),
        (
            result("success", "stop_reason", json!("refusal")),
            "declined to continue",
        ),
        (context, "maximum context length"),
    ] {
        let events = feed(&mut prompted(), frame);
        let told = |event: &AdapterEvent| {
            matches!(event, AdapterEvent::TerminalReason {
                reason: TurnTerminalReason::Other,
                message: Some(message),
                ..
            } if message.as_str().contains(expected))
        };
        assert!(events.iter().any(told), "{expected}: {events:?}");
        assert!(
            matches!(
                events.last(),
                Some(AdapterEvent::Turn {
                    state: TurnState::Failed,
                    ..
                })
            ),
            "{expected}: {events:?}"
        );
    }
}

#[test]
fn an_approval_card_says_why_claude_asks_but_not_what_it_already_shows() {
    let reason = |file: &str, details: &[(&str, &str)]| {
        let input = json!({"file_path":file,"content":"hi"});
        let mut request = can_use_tool("cli-1", "Write", "t1", input);
        for (key, value) in details {
            request["request"][key] = json!(value);
        }
        match card_with_payload(&feed(&mut prompted(), request)) {
            Some((_, NormalizedPayload::PermissionRequest { reason, .. })) => {
                reason.map(|reason| reason.as_str().to_owned())
            }
            other => panic!("approval card: {other:?}"),
        }
    };
    let told = reason(
        "/w/secrets/api.key",
        &[
            ("decision_reason", "Path is outside the allowed folders"),
            ("blocked_path", "/w/secrets/api.key"),
            ("description", "Update service key configuration"),
        ],
    )
    .expect("a reason");
    for part in [
        "Path is outside the allowed folders",
        "Blocked path: secrets/api.key",
        "Update service key configuration",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert_eq!(
        reason("/w/README.md", &[("description", "README.md")]),
        None
    );
}

#[test]
fn a_refused_sign_in_ends_the_turn_and_says_what_claude_code_said() {
    let failed = |code: &str, result: &str| {
        [
            json!({"type":"assistant","parent_tool_use_id":null,"error":code,
                "message":{"id":"synthetic","content":[]}}),
            json!({"type":"result","subtype":"success","is_error":true,"result":result,"usage":{}}),
        ]
    };
    let expired = "Failed to authenticate: OAuth session expired and could not be refreshed";
    for (code, result, expected) in [
        ("authentication_failed", expired, expired),
        (
            "oauth_org_not_allowed",
            "",
            "organization does not allow OAuth",
        ),
        ("account_on_hold", "", "account is on hold"),
    ] {
        let mut runtime = prompted();
        let [report, end] = failed(code, result);
        feed(&mut runtime, report);
        let refused = runtime.ingest(&frame(end), &Mapper);
        assert!(
            matches!(refused, Err(AdapterRuntimeError::SignInRequired)),
            "{code}"
        );
        let detail = runtime.refusal_detail().expect("refusal detail");
        let message = detail.message().expect("detail message");
        assert!(message.contains(expected), "{code}: {message}");
        if code == "authentication_failed" {
            let retry = detail.remediation().is_some_and(|h| h.starts_with("Retry"));
            assert!(retry, "{detail:?}");
        }
    }
}

#[test]
fn a_lost_sign_in_stops_a_turn_or_a_start_and_only_warns_an_idle_chat() {
    let status = |authenticating: bool| json!({"type":"auth_status","isAuthenticating":authenticating,"error":"Run claude auth login"});
    let mut opening = super::runtime();
    let initialize = send(&mut opening, AdapterCommand::Initialize);
    let started = json!({"commands":[],"current_permission_mode":"default"});
    reply(&mut opening, &initialize, started);
    send(
        &mut opening,
        AdapterCommand::NewSession {
            native_root: "/w".into(),
            model: None,
        },
    );
    for (case, mut runtime) in [("turn", prompted()), ("start", opening)] {
        let refused = runtime.ingest(&frame(status(false)), &Mapper);
        assert!(
            matches!(refused, Err(AdapterRuntimeError::SignInRequired)),
            "{case}"
        );
        let detail = runtime.refusal_detail().expect("refusal detail");
        assert_eq!(detail.message(), Some("Run claude auth login"), "{case}");
    }

    let mut idle = ready();
    assert!(notices(&feed(&mut idle, status(true))).is_empty());
    assert_eq!(
        notices(&feed(&mut idle, status(false))),
        [(SessionNoticeLevel::Warning, "Run claude auth login".into())]
    );
}

#[test]
fn servers_and_plugins_that_did_not_start_are_warned_about() {
    let events = feed(
        &mut prompted(),
        json!({
            "type": "system",
            "subtype": "init",
            "session_id": "s",
            "mcp_servers": [
                {"name": "linear", "status": "failed"},
                {"name": "github", "status": "needs-auth"},
                {"name": "postgres", "status": "connected"}
            ],
            "plugin_errors": [{"name": "acme-plugin", "error": "missing manifest"}]
        }),
    );
    let got = notices(&events);
    let expected = [
        ("linear", "failed"),
        ("github", "needs sign-in"),
        ("acme-plugin", "missing manifest"),
    ];
    assert_eq!(got.len(), expected.len(), "{got:?}");
    for ((level, text), (name, problem)) in got.iter().zip(expected) {
        assert_eq!(*level, SessionNoticeLevel::Warning, "{name}");
        assert!(text.contains(name) && text.contains(problem), "{text}");
    }
}

#[test]
fn each_claude_code_tool_shows_as_its_kind_of_work_with_a_plain_title() {
    use ToolCategory::{Execute, Extension, List, Read, SwitchMode};
    for (name, input, category, label) in [
        (
            "Monitor",
            json!({"description":"dev server logs","command":"tail -f dev.log"}),
            Execute,
            "Monitor dev server logs",
        ),
        (
            "EnterWorktree",
            json!({"name":"feat-auth"}),
            SwitchMode,
            "Enter worktree feat-auth",
        ),
        (
            "Skill",
            json!({"skill":"review"}),
            Extension,
            "Run skill review",
        ),
        ("LS", json!({"path":"/w/src"}), List, "List "),
        (
            "BashOutput",
            json!({"bash_id":"sh-9"}),
            Read,
            "Read task output sh-9",
        ),
        (
            "KillShell",
            json!({"shell_id":"sh-9"}),
            Execute,
            "Stop task sh-9",
        ),
        ("TodoRead", json!({}), Read, ""),
    ] {
        let events = feed(&mut prompted(), tool_use("m1", "t1", name, input));
        let shown = events.iter().any(|event| {
            matches!(event, AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall { category: kind, label: title, .. },
                ..
            } if *kind == category && title.as_str().starts_with(label))
        });
        assert!(shown, "{name}: {events:?}");
    }
    let planned = feed(
        &mut prompted(),
        tool_use("m1", "t1", "TaskCreate", json!({"subject":"Refactor"})),
    );
    let row = |event: &AdapterEvent| {
        matches!(
            event,
            AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall { .. },
                ..
            }
        )
    };
    assert!(!planned.iter().any(row), "a task belongs to the plan");
}

#[test]
fn an_mcp_tool_shows_its_server_and_input_in_either_wire_shape() {
    let prefixed = tool_use("m1", "t1", "mcp__github__get_pr", json!({"number":42}));
    let mut typed = tool_use("m1", "t1", "get_pr", json!({"number":42}));
    typed["message"]["content"][0]["type"] = json!("mcp_tool_use");
    typed["message"]["content"][0]["server_name"] = json!("github");
    for (shape, call) in [("prefixed", prefixed), ("typed", typed)] {
        let events = feed(&mut prompted(), call);
        let shown = events.iter().any(|event| {
            matches!(event, AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall {
                    category: ToolCategory::Mcp,
                    label,
                    input_summary: Some(input),
                    execution,
                    ..
                },
                ..
            } if label.as_str() == "get_pr"
                && input.as_str().contains("42")
                && execution.mcp_server.as_ref().is_some_and(|s| s.as_str() == "github"))
        });
        assert!(shown, "{shape}: {events:?}");
    }
}

#[test]
fn a_mode_claudes_own_settings_switch_off_is_not_offered() {
    use sage_acp_protocol::access_mode::SessionAccessMode::{Auto, FullAccess};
    let forbidden =
        |effective| crate::sdk::probe::modes_forbidden_by(&json!({ "effective": effective }));
    let both = json!({
        "permissions": {"disableBypassPermissionsMode": "disable", "disableAutoMode": "disable"}
    });
    assert_eq!(forbidden(both), [FullAccess, Auto]);
    assert_eq!(forbidden(json!({"disableAutoMode": "disable"})), [Auto]);
    assert!(forbidden(json!({"permissions": {"defaultMode": "auto"}})).is_empty());
}
