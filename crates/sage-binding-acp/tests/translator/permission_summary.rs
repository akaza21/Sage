use serde_json::{Value, json};

use sage_acp_core::NoResources;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory};
use sage_binding_acp::{StandardAcpEvent, StandardAcpTranslator};

use super::{antigravity_turn, ask, payloads, send};

fn started(tool: Value) -> (StandardAcpTranslator, Vec<NormalizedPayload>) {
    let mut translator = antigravity_turn();
    let mut update = tool;
    update["sessionUpdate"] = json!("tool_call");
    update["toolCallId"] = json!("tool-1");
    update["status"] = json!("pending");
    let shown = send(&mut translator, &NoResources, update);
    (translator, shown)
}

fn summary_of(payloads: &[NormalizedPayload]) -> String {
    payloads
        .iter()
        .find_map(|payload| match payload {
            NormalizedPayload::PermissionRequest { summary, .. } => {
                Some(summary.as_str().to_owned())
            }
            _ => None,
        })
        .expect("one permission request")
}

fn shell_summary(command: &str) -> String {
    let (mut translator, _) = started(json!({"title": "PowerShell"}));
    summary_of(&ask(
        &mut translator,
        json!({"toolCallId": "tool-1", "title": "PowerShell", "rawInput": {"command": command}}),
        json!([{"optionId": "allow-once", "name": "Yes", "kind": "allow_once"}]),
    ))
}

#[test]
fn only_structural_acp_subagent_signals_choose_the_subagent_category() {
    for (signal, expected) in [
        (json!({"kind": "subagent"}), ToolCategory::Subagent),
        (
            json!({"_meta": {"toolName": "Task"}}),
            ToolCategory::Subagent,
        ),
        (
            json!({"_meta": {"claudeCode": {"toolName": "Agent"}}}),
            ToolCategory::Subagent,
        ),
        (
            json!({"title": "Task Agent delegation"}),
            ToolCategory::Other,
        ),
    ] {
        let (_, shown) = started(signal.clone());
        assert!(
            shown.iter().any(|payload| matches!(payload,
                NormalizedPayload::ToolCall { category, .. } if *category == expected)),
            "{signal}"
        );
    }
}

#[test]
fn only_usable_permission_options_are_offered() {
    let (mut translator, _) = started(json!({"title": "Read page"}));
    let asked = ask(
        &mut translator,
        json!({"toolCallId": "tool-1"}),
        json!([{"optionId": "", "name": "Yes", "kind": "allow_once"},
            {"optionId": "reject", "name": "No", "kind": "reject_once"}]),
    );
    let card = serde_json::to_value(&asked[0]).unwrap();
    assert_eq!(
        card["payload"]["offeredOptionKinds"],
        json!(["reject_once"])
    );
}

#[test]
fn harness_refusal_carries_a_visible_reason() {
    let (mut translator, _) = started(json!({"kind": "execute"}));
    let events: Vec<StandardAcpEvent> = translator
        .translate_prompt_result_value(json!({
            "jsonrpc": "2.0", "id": "prompt-1",
            "result": { "stopReason": "refusal" }
        }))
        .expect("refusal translates");
    assert!(payloads(events).iter().any(|payload| matches!(payload,
        NormalizedPayload::Error { message, .. } if message.as_str() == "Declined by Antigravity"
    )));
}

#[test]
fn a_shell_permission_shows_the_exact_command_or_says_why_it_cannot() {
    let long_command = "$deadline=(Get-Date).AddSeconds(120); while (-not (Test-Path -LiteralPath release.txt) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }";
    let oversized = "a".repeat(65_537);
    for (command, shown) in [
        (long_command, long_command),
        (oversized.as_str(), "command too long to display"),
        (
            "Get-Content secrets.txt\0; Remove-Item everything",
            "command cannot be displayed safely",
        ),
        (
            "Remove-Item \u{202e}tmp\u{202c} \u{2066}keep\u{2069}",
            "Remove-Item tmp keep",
        ),
    ] {
        assert_eq!(shell_summary(command), shown);
    }
}

#[test]
fn permission_command_summaries_redact_sensitive_forms() {
    for (command, private) in [
        ("MY_SECRET=hunter2", "hunter2"),
        ("--auth-token=abc123", "abc123"),
        ("-Password abc123", "abc123"),
        ("--pass abc123", "abc123"),
        ("AUTH=Bearer abc123", "abc123"),
        ("Bearer abc123", "abc123"),
        ("Basic abc123", "abc123"),
        ("mysql -u x -p secret", "secret"),
        ("mysql -psecret", "secret"),
        ("sshpass -p secret", "secret"),
        ("-H 'Authorization: Token abc123'", "abc123"),
        ("Authorization: abc123", "abc123"),
        ("Cookie: abc123", "abc123"),
        ("X-Api-Key: abc123", "abc123"),
        ("Authorization: 'abc123'", "abc123"),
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
        ("$env:API_KEY = 'hunter2'", "hunter2"),
        (
            "--password 'mixed \"quote\" secret'",
            "mixed \"quote\" secret",
        ),
        ("sk-abc123", "sk-abc123"),
        ("ghp_abc123", "ghp_abc123"),
        ("xoxb-abc123", "xoxb-abc123"),
        ("https://user:pass@example.com/", "user:pass"),
        ("git clone https://tok@host.test/repo", "tok"),
        ("--with-token < secret.txt", "secret.txt"),
        ("$env:API_KEY='hunter2'", "hunter2"),
    ] {
        let shown = shell_summary(command);
        assert!(!shown.contains(private), "{command}: {shown}");
        assert!(shown.contains("[redacted]"), "{command}: {shown}");
    }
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
            shell_summary(command),
            "command hidden: contains content Sage will not display; review before approving"
        );
    }
    assert_eq!(
        shell_summary("cat <<'EOF'\nhunter2\nEOF"),
        "cat <<'EOF'\n[redacted]\nEOF"
    );
}

#[test]
fn shell_permission_includes_sanitized_cwd_when_provided() {
    let (mut translator, _) = started(json!({"title": "PowerShell"}));
    let events = translator
        .translate_permission_request_value_with_roots(
            json!({"jsonrpc": "2.0", "id": 8, "method": "session/request_permission", "params": {
                "sessionId": "session-1",
                "toolCall": {"toolCallId": "tool-1", "title": "PowerShell", "rawInput": {
                    "command": "git -C D:\\OtherRepo status",
                    "cwd": "D:\\Sage\\crates\\sage-db"
                }},
                "options": [{"optionId": "allow-once", "name": "Yes", "kind": "allow_once"}]
            }}),
            &[std::path::Path::new(r"D:\Sage")],
        )
        .expect("permission with cwd translates");
    assert_eq!(
        summary_of(&payloads(events)),
        "git -C D:\\OtherRepo status\n(cwd: crates/sage-db)"
    );
}

#[test]
fn an_edit_permission_shows_the_lines_that_change() {
    for (path, named) in [
        ("/w/a.txt", "File a.txt"),
        ("a.txt", "File a.txt"),
        ("/other/a.txt", "File a.txt\n/other/a.txt"),
        ("/w/../a.txt", "File a.txt\n[redacted]"),
        ("~/a.txt", "File a.txt\n[redacted]"),
    ] {
        let (mut translator, _) = started(json!({"title": "File a.txt", "kind": "edit"}));
        let asked = translator.translate_permission_request_value_with_roots(
            json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {
                "sessionId": "session-1",
                "toolCall": {"toolCallId": "tool-1", "title": "File a.txt", "kind": "edit", "content": [
                    {"type": "diff", "path": path, "oldText": "one\ntwo\n",
                        "newText": "one\nTOKEN=hunter2hunter2\n"}]},
                "options": [{"optionId": "allow-once", "name": "Yes", "kind": "allow_once"}]
            }}),
            &[std::path::Path::new("/w")],
        );
        assert_eq!(
            summary_of(&payloads(asked.unwrap())),
            format!("{named}\n one\n-two\n+[redacted]")
        );
    }
}
