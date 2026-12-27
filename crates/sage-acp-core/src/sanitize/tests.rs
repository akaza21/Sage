use super::*;
use crate::command_summary::sanitize_command_summary_with_roots;

#[test]
fn retained_commands_and_output_hide_paths_after_shell_boundaries_at_any_position() {
    for prefix in [String::new(), "x".repeat(600)] {
        for boundary in [">", ">>", "2>", "<", "|", ";", "&&", "$(", "`"] {
            for path in [
                "/home/alice/private.txt",
                r"C:\Users\Alice\private.txt",
                r"\\server\private\file.txt",
            ] {
                let input = format!("echo {prefix}{boundary}{path}");
                assert!(
                    sanitize_command_summary_with_roots(&input, &[]).is_err(),
                    "{input}"
                );
                let shown = sanitized_command_output(&input).unwrap();
                assert!(!shown.contains(path), "{input}: {shown}");
                assert!(shown.contains("[redacted]"), "{input}: {shown}");
            }
        }
    }
}

#[test]
fn retained_commands_and_output_redact_complete_quoted_secret_values() {
    for marker in ["--token ", "PASSWORD=", "Authorization: Bearer "] {
        for value in [
            "'private value'",
            "\"private value\"",
            "'private \"nested\" value'",
            "\"private \\\"nested\\\" value\"",
        ] {
            let input = format!(
                "echo {} {marker}{value} {marker}{value}\nnext",
                "x".repeat(600)
            );
            for shown in [
                sanitize_command_summary_with_roots(&input, &[])
                    .unwrap()
                    .as_str()
                    .to_owned(),
                sanitized_command_output(&input).unwrap(),
            ] {
                for secret in ["private", "value", "nested"] {
                    assert!(!shown.contains(secret), "{input}: {shown}");
                }
                assert!(shown.contains("[redacted]"), "{input}: {shown}");
                assert!(shown.ends_with("next"), "{input}: {shown}");
            }
        }
    }
}

#[test]
fn source_comment_markers_survive_while_embedded_paths_stay_redacted() {
    let source =
        sanitized_command_output("/// doc // line /* block */ render(\"</div>\"); a//b").unwrap();
    assert_eq!(
        source,
        "/// doc // line /* block */ render(\"</div>\"); a//b"
    );
    let embedded =
        sanitized_command_output("open(\"/home/probe/secret.txt\") </home/probe/x>").unwrap();
    assert_eq!(embedded, "[redacted] [redacted]");
}

#[test]
fn quoted_paths_and_secret_tails_are_fully_redacted_without_hiding_safe_following_text() {
    for input in [
        "--secret private\\ value safe",
        "cat '/home/alice/private file.txt' safe",
        r#"cat "C:\Users\Alice\private file.txt" safe"#,
    ] {
        let output = sanitized_command_output(input).unwrap();
        assert!(!output.contains("private"), "{input}: {output}");
        assert!(!output.contains("value"), "{input}: {output}");
        assert!(!output.contains("file.txt"), "{input}: {output}");
        assert!(output.ends_with(" safe"), "{input}: {output}");
    }
    for input in [
        "--token 'private value",
        "PASSWORD=\"private value",
        "Authorization: Basic private value\nnext",
    ] {
        let output = sanitized_command_output(input).unwrap();
        assert!(!output.contains("private"), "{input}: {output}");
        assert!(!output.contains("value"), "{input}: {output}");
    }
}

#[test]
fn redaction_expansion_remains_bounded_for_command_and_output_values() {
    assert!(normalized_text::<9>("text", "--token a").is_err());
    assert!(
        sanitize_command_summary_with_roots(&format!("{} --token a", "x".repeat(65_526)), &[])
            .is_err()
    );
    let output = sanitized_command_output(&"--pw a ".repeat(149_796)).unwrap();
    assert_eq!(output.len(), 2_396_736);
    assert!(sanitized_command_output(&"x".repeat(1_048_577)).is_err());
}

#[test]
fn shell_paths_do_not_inherit_source_comment_or_markup_exemptions() {
    for input in [
        "cat /*/private.txt",
        "cat </private.txt",
        "echo >/\u{7528}\u{6237}/private.txt",
        "cat '/*private/notes.txt'",
        "cat </private>public",
        "cat //home/alice/private.txt",
        "cat //server/share/private.txt",
        r"cat \/home/alice/private.txt",
        r"cat C\:\\Users\Alice\private.txt",
    ] {
        assert!(
            sanitize_command_summary_with_roots(input, &[]).is_err(),
            "{input}"
        );
        assert!(
            !sanitized_command_output(input).unwrap().contains("private"),
            "{input}"
        );
    }
}

#[test]
fn authorization_headers_and_substitution_values_share_complete_redaction() {
    for input in [
        "echo Authorization: Digest nonce=\"private value\"",
        "AUTH=Bearer 'private value'",
        "curl -H\"Authorization: Basic private value\"",
        "TOKEN=$(printf '%s' 'private value') env",
        "TOKEN=`printf '%s' 'private value'` env",
        "--token $(printf '%s' 'private value') env",
    ] {
        for shown in [
            sanitize_command_summary_with_roots(input, &[])
                .unwrap_or_else(|error| panic!("{input}: {error:?}"))
                .as_str()
                .to_owned(),
            sanitized_command_output(input).unwrap(),
        ] {
            assert!(!shown.contains("private"), "{input}: {shown}");
            assert!(!shown.contains("value"), "{input}: {shown}");
        }
    }
}

#[test]
fn separators_and_marker_names_inside_secret_values_are_literal_content() {
    for (input, expected) in [
        ("--token \"a=b private\" safe", "--token [redacted] safe"),
        (
            "--token account='first private value' safe",
            "--token [redacted] safe",
        ),
        ("TOKEN=prefix'first private value' safe", "[redacted] safe"),
        (
            "curl -H 'X-Api-Key: private value' safe",
            "curl -H [redacted] safe",
        ),
        ("echo --token='private' safe", "echo [redacted] safe"),
        (
            "--token --password 'private value' safe",
            "--token [redacted] [redacted] safe",
        ),
        ("\"TOKEN=private value\" safe", "[redacted] safe"),
        ("TOKEN='private --token' safe", "[redacted] safe"),
        (
            "--secret 'Authorization: private value' safe",
            "--secret [redacted] safe",
        ),
    ] {
        assert_eq!(sanitized_command_output(input).unwrap(), expected);
        assert_eq!(
            sanitize_command_summary_with_roots(input, &[])
                .unwrap()
                .as_str(),
            expected
        );
    }
}

#[test]
fn labels_lose_control_and_bidi_characters_that_message_text_keeps() {
    let message = "\u{1f469}\u{200d}\u{1f4bb}\ta\u{202e}b\n\u{200b}\u{feff}tail";
    let text = normalized_text::<512>("text", message).unwrap();
    assert_eq!(text.as_str(), message);
    let label = normalized_label_text::<512>("toolLabel", message).unwrap();
    assert_eq!(label.as_str(), "\u{1f469}\u{1f4bb}\tab\ntail");
    let text = normalized_text::<512>("text", "to\u{0}ken=ab\u{0}cd").unwrap();
    assert_eq!(text.as_str(), "[redacted]");
}

#[test]
fn claude_step_08_prose_tool_label_and_read_output_survive_shell_syntax() {
    let prose = "Here's the file's exact contents:\n```text\nread-only harness probe\n```";
    assert_eq!(
        normalized_text::<512>("text", prose).unwrap().as_str(),
        prose
    );
    let label = "Search for `alpha.txt` in the project's files";
    assert_eq!(
        normalized_label_text::<512>("toolLabel", label)
            .unwrap()
            .as_str(),
        label
    );
    let output = "```text\n1\tread-only harness probe\n3\t```";
    assert_eq!(sanitized_content_output(output).unwrap(), output);
    assert_eq!(sanitized_command_output(output).unwrap(), output);
}

#[test]
fn secrets_are_hidden_everywhere_and_paths_only_outside_prose() {
    for (input, prose, output) in [
        (
            r"sk-ant-secret C:\private\file.txt /private/file Bearer abc123 safe",
            r"[redacted] C:\private\file.txt /private/file Bearer [redacted] safe",
            "[redacted] [redacted] [redacted] Bearer [redacted] safe",
        ),
        (
            r"Write --target=C:\Users\Alice\secret.txt note:/home/probe/x tail",
            r"Write --target=C:\Users\Alice\secret.txt note:/home/probe/x tail",
            "Write [redacted] [redacted] tail",
        ),
        (
            "Here's token=private https://user:pass@example.com/x tail",
            "Here's [redacted] [redacted] tail",
            "Here's [redacted] [redacted] tail",
        ),
        (
            "Fetch https://example.com/docs and http://a.b/c",
            "Fetch https://example.com/docs and http://a.b/c",
            "Fetch https://example.com/docs and http://a.b/c",
        ),
    ] {
        let shown = normalized_text::<512>("text", input).unwrap();
        assert_eq!(shown.as_str(), prose);
        assert_eq!(sanitized_command_output(input).unwrap(), output);
        assert_eq!(sanitized_content_output(input).unwrap(), output);
    }
}

#[test]
fn authorization_schemes_and_mixed_case_bearer_never_expose_values() {
    for (input, expected) in [
        ("bearer abc123 tail", "bearer [redacted] tail"),
        (
            "\"Bearer\", \t\r\nopaque-command-credential tail",
            "\"Bearer\", \t\r\n[redacted] tail",
        ),
        (
            "Authorization: Basic abc123\nordinary prose",
            "Authorization: [redacted] [redacted]\nordinary prose",
        ),
        (
            "Proxy-Authorization: Token abc123\nnext",
            "Proxy-Authorization: [redacted] [redacted]\nnext",
        ),
        (
            "Authorization: Bearer\nordinary prose",
            "Authorization: [redacted]\nordinary prose",
        ),
        (
            "Authorization: --token\nordinary prose",
            "Authorization: [redacted]\nordinary prose",
        ),
    ] {
        assert_eq!(
            normalized_text::<512>("text", input).unwrap().as_str(),
            expected
        );
        assert_eq!(sanitized_command_output(input).unwrap(), expected);
    }
}

#[test]
fn a_long_label_is_redacted_whole_before_it_is_clipped() {
    let input = format!(
        "{} sk-ant-api03-secretvalue Bearer abc123 tail",
        "x".repeat(490)
    );
    let label = normalized_label_text::<512>("toolLabel", &input).unwrap();
    assert_eq!(
        label.as_str(),
        format!("{} [redacted] Bearer \u{2026}", "x".repeat(490))
    );
}
