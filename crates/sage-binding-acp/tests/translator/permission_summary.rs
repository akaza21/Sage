use serde_json::{Value, json};

use sage_acp_core::NoResources as ForeignResources;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory};
use sage_binding_acp::{
    StandardAcpEvent as AdapterEvent, StandardAcpProfile, StandardAcpTranslator, profile_for,
};

fn curated() -> &'static StandardAcpProfile {
    profile_for("antigravity").expect("profile")
}

#[test]
fn only_structural_acp_subagent_signals_choose_the_subagent_category() {
    for (signal, expected) in [
        (
            json!({"kind": "subagent", "title": "Delegated work"}),
            ToolCategory::Subagent,
        ),
        (
            json!({"_meta": {"toolName": "Task"}, "title": "Delegated work"}),
            ToolCategory::Subagent,
        ),
        (
            json!({"_meta": {"claudeCode": {"toolName": "Agent"}}, "title": "Delegated work"}),
            ToolCategory::Subagent,
        ),
        (
            json!({"title": "Task Agent delegation"}),
            ToolCategory::Other,
        ),
    ] {
        let mut translator = StandardAcpTranslator::new(curated(), "session-1").unwrap();
        translator.begin_prompt("prompt-1").unwrap();
        let mut update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tool-1",
            "status": "pending"
        });
        update
            .as_object_mut()
            .unwrap()
            .extend(signal.as_object().unwrap().clone());
        let events = translator.translate_notification_value(
            json!({"method": "session/update", "params": {"sessionId": "session-1", "update": update}}),
            &ForeignResources,
        ).unwrap();
        assert!(events.iter().any(|event| matches!(event,
            AdapterEvent::Item { payload: NormalizedPayload::ToolCall { category, .. }, .. }
            if *category == expected)));
    }
}

fn started(profile: &'static StandardAcpProfile, tool: Value) -> StandardAcpTranslator {
    let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
    translator.begin_prompt("prompt-1").expect("prompt opens");
    let mut update = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "tool-1",
        "status": "pending",
    });
    let object = update.as_object_mut().expect("update object");
    for (key, value) in tool.as_object().expect("tool object") {
        object.insert(key.clone(), value.clone());
    }
    let frame = json!({
        "method": "session/update",
        "params": { "sessionId": "session-1", "update": update },
    });
    translator
        .translate_notification_value(frame, &ForeignResources)
        .expect("tool starts");
    translator
}

fn permission_events(translator: &mut StandardAcpTranslator, tool: Value) -> Vec<AdapterEvent> {
    let mut call = json!({ "toolCallId": "tool-1" });
    let object = call.as_object_mut().expect("tool call object");
    for (key, value) in tool.as_object().expect("tool object") {
        object.insert(key.clone(), value.clone());
    }
    let frame = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "session/request_permission",
        "params": {
            "sessionId": "session-1",
            "toolCall": call,
            "options": [{ "optionId": "allow-once", "name": "Yes", "kind": "allow_once" }],
        },
    });
    translator
        .translate_permission_request_value(frame)
        .expect("permission request translates")
}

#[test]
fn reject_only_permission_preserves_offered_option_kinds() {
    let mut translator = started(curated(), json!({"title":"Read page"}));
    let events = translator
        .translate_permission_request_value(json!({
            "jsonrpc":"2.0","id":9,"method":"session/request_permission",
            "params":{"sessionId":"session-1","toolCall":{"toolCallId":"tool-1"},
                "options":[{"optionId":"reject","name":"No","kind":"reject_once"}]}
        }))
        .unwrap();
    let payload = events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::Item {
                payload: payload @ NormalizedPayload::PermissionRequest { .. },
                ..
            } => Some(serde_json::to_value(payload).unwrap()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        payload["payload"]["offeredOptionKinds"],
        json!(["reject_once"])
    );
}

#[test]
fn allow_once_without_usable_option_id_is_not_offered() {
    let mut translator = started(curated(), json!({"title":"Read page"}));
    let events = translator
        .translate_permission_request_value(json!({
            "jsonrpc":"2.0","id":10,"method":"session/request_permission",
            "params":{"sessionId":"session-1","toolCall":{"toolCallId":"tool-1"},
                "options":[{"optionId":"","name":"Yes","kind":"allow_once"},
                    {"optionId":"reject","name":"No","kind":"reject_once"}]}
        }))
        .unwrap();
    let payload = events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::Item {
                payload: payload @ NormalizedPayload::PermissionRequest { .. },
                ..
            } => Some(serde_json::to_value(payload).unwrap()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        payload["payload"]["offeredOptionKinds"],
        json!(["reject_once"])
    );
}

const SHELL_COMMAND: &str = "$hr6Deadline=(Get-Date).AddSeconds(120); while (-not (Test-Path -LiteralPath hr6-release.txt) -and (Get-Date) -lt $hr6Deadline) { Start-Sleep -Seconds 2 }";

fn shell_permission(title: &str, command: Value) -> Vec<AdapterEvent> {
    let mut translator = started(curated(), json!({ "title": title }));
    permission_events(
        &mut translator,
        json!({ "title": title, "rawInput": { "command": command } }),
    )
}

fn shell_summary(title: &str, command: Value) -> String {
    let events = shell_permission(title, command);
    summary_of(&events)
}

fn summary_of(events: &[AdapterEvent]) -> String {
    events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::Item {
                payload: NormalizedPayload::PermissionRequest { summary, .. },
                ..
            } => Some(summary.as_str().to_owned()),
            _ => None,
        })
        .expect("one permission request item")
}

#[test]
fn a_shell_permission_shows_the_exact_command_it_would_run() {
    assert_eq!(
        shell_summary("PowerShell", Value::from(SHELL_COMMAND)),
        SHELL_COMMAND
    );
}

#[test]
fn harness_refusal_carries_a_visible_reason() {
    let mut translator = started(curated(), json!({ "kind": "execute" }));
    let events = translator
        .translate_prompt_result_value(json!({
            "jsonrpc": "2.0", "id": "prompt-1",
            "result": { "stopReason": "refusal" }
        }))
        .expect("refusal translates");
    assert!(events.iter().any(|event| matches!(event,
        AdapterEvent::Item {
            payload: NormalizedPayload::Error { message, .. }, ..
        } if message.as_str() == "Declined by Antigravity"
    )));
}

#[test]
fn an_oversized_command_fails_closed_instead_of_showing_a_prefix() {
    let command = "a".repeat(65_537);
    let summary = shell_summary("PowerShell", Value::from(command.clone()));
    assert_eq!(summary, "command too long to display");
    assert!(!command.starts_with(&summary), "{summary}");
}

#[test]
fn a_command_hiding_its_tail_behind_a_null_never_reaches_the_card() {
    let command = format!("Get-Content secrets.txt{}; Remove-Item everything", '\0');
    let summary = shell_summary("PowerShell", Value::from(command));
    assert_eq!(summary, "command cannot be displayed safely");
}

#[test]
fn a_bidi_override_cannot_reorder_the_command_the_card_shows() {
    let command = format!("Remove-Item {}tmp{} keep", '\u{202e}', '\u{202c}');
    assert_eq!(
        shell_summary("PowerShell", Value::from(command)),
        "Remove-Item tmp keep"
    );
}

#[test]
fn permission_command_summaries_redact_sensitive_forms() {
    for (command, private) in [
        ("API_KEY=hunter2", "hunter2"),
        ("MY_SECRET=hunter2", "hunter2"),
        ("--auth-token=abc123", "abc123"),
        ("--password abc123", "abc123"),
        ("-Password abc123", "abc123"),
        ("--pass abc123", "abc123"),
        ("--pw=abc123", "abc123"),
        ("AUTH=Bearer abc123", "abc123"),
        ("Bearer abc123", "abc123"),
        ("Bearer:abc123", "abc123"),
        ("Basic abc123", "abc123"),
        ("Basic:abc123", "abc123"),
        ("mysql -u x -p secret", "secret"),
        ("mysql -psecret", "secret"),
        ("sshpass -p secret", "secret"),
        ("-H 'Authorization: Token abc123'", "abc123"),
        ("Authorization: abc123", "abc123"),
        ("Proxy-Authorization: abc123", "abc123"),
        ("Cookie: abc123", "abc123"),
        ("X-Api-Key: abc123", "abc123"),
        ("X-Auth-Token: abc123", "abc123"),
        ("Authorization: 'abc123'", "abc123"),
        ("X-Api-Key: \"abc123\"", "abc123"),
        ("Authorization : 'abc123'", "abc123"),
        ("mysql -p\"my secret\"", "my secret"),
        ("mysql -pmy\\ secret", "my\\ secret"),
        ("mysql -pmy` secret", "my` secret"),
        ("curl -u user:pass https://example.test", "user:pass"),
        ("curl --user user:pass https://example.test", "user:pass"),
        (
            "curl --proxy-user user:pass https://example.test",
            "user:pass",
        ),
        ("curl -uuser:pass https://example.test", "user:pass"),
        ("curl --user=user:pass https://example.test", "user:pass"),
        ("$env:API_KEY = 'hunter2'", "hunter2"),
        ("export API_KEY = hunter2", "hunter2"),
        (
            "--password 'mixed \"quote\" secret'",
            "mixed \"quote\" secret",
        ),
        ("sk-abc123", "sk-abc123"),
        ("ghp_abc123", "ghp_abc123"),
        ("xoxb-abc123", "xoxb-abc123"),
        ("https://user:pass@example.com/", "user:pass"),
        ("git clone https://tok@host.test/repo", "tok"),
        ("git clone https://x-access-token:abc@host.test/repo", "abc"),
        ("git clone https://oauth2:abc@host.test/repo", "abc"),
        ("--with-token < secret.txt", "secret.txt"),
        ("$env:API_KEY='hunter2'", "hunter2"),
    ] {
        let shown = shell_summary("PowerShell", Value::from(command));
        assert!(!shown.contains(private), "{command}: {shown}");
        assert!(shown.contains("[redacted]"), "{command}: {shown}");
    }
    let shown = shell_summary("PowerShell", Value::from("Get-\u{202e}Content"));
    assert_eq!(shown, "Get-Content");
    let shown = shell_summary("PowerShell", Value::from("Get-\u{2066}Content\u{2069}"));
    assert_eq!(shown, "Get-Content");
}

#[test]
fn embedded_absolute_paths_hide_the_whole_permission_command() {
    for command in [
        "file:///C:/secret",
        "note:/home/secret",
        "mysql -p'unbalanced",
        "cat <<EOF\nhunter2",
        "@'hunter2'@",
    ] {
        assert_eq!(
            shell_summary("PowerShell", Value::from(command)),
            "command hidden: contains content Sage will not display; review before approving"
        );
    }
    assert_eq!(
        shell_summary("PowerShell", Value::from("cat <<'EOF'\nhunter2\nEOF")),
        "cat <<'EOF'\n[redacted]\nEOF"
    );
}

#[test]
fn shell_permission_includes_sanitized_cwd_when_provided() {
    let mut translator = started(curated(), json!({ "title": "PowerShell" }));
    let events = translator
        .translate_permission_request_value_with_roots(
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "session-1",
                    "toolCall": {
                        "toolCallId": "tool-1",
                        "title": "PowerShell",
                        "rawInput": {
                            "command": "git -C D:\\OtherRepo status",
                            "cwd": "D:\\Sage\\crates\\sage-db"
                        }
                    },
                    "options": [{ "optionId": "allow-once", "name": "Yes", "kind": "allow_once" }],
                },
            }),
            &[std::path::Path::new(r"D:\Sage")],
        )
        .expect("permission with cwd translates");
    assert_eq!(
        summary_of(&events),
        "git -C D:\\OtherRepo status\n(cwd: crates/sage-db)"
    );
}

#[test]
fn an_edit_permission_shows_the_lines_that_change() {
    let mut translator = started(curated(), json!({"title":"File a.txt","kind":"edit"}));
    let events = permission_events(
        &mut translator,
        json!({"title":"File a.txt","kind":"edit","content":[
            {"type":"diff","path":"/w/a.txt","oldText":"one\ntwo\n","newText":"one\nTOKEN=hunter2hunter2\n"}]}),
    );
    assert_eq!(summary_of(&events), "File a.txt\n one\n-two\n+[redacted]");
}
