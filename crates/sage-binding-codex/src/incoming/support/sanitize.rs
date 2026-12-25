use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};

use super::IngressError;
use sage_acp_core::{
    Mode, hide_piped_secrets, redact_token, reply_text, rewrite_workspace_command_paths,
    sanitize_command_summary_with_roots, sanitized_content_output,
};

pub(crate) fn sanitize(value: &str) -> String {
    reply_text(value)
}

pub(crate) fn sanitize_tool_text(value: &str) -> String {
    sanitized_content_output(value).unwrap_or_else(|_| "[redacted]".to_owned())
}

pub(crate) fn sanitize_hiding_paths(value: &str) -> String {
    sanitize_with_limit(value, usize::MAX, Mode::Prose).unwrap_or_default()
}

pub(crate) fn sanitized_command_output(value: &str) -> Result<String, IngressError> {
    let maximum_input = LIMITS.wire.frame_bytes as usize;
    if value.len() > maximum_input {
        return Err(IngressError::Content);
    }
    sanitize_with_limit(
        value,
        maximum_input.saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES),
        Mode::CommandOutput,
    )
    .ok_or(IngressError::Content)
}

pub(crate) fn sanitized_command_line(value: &str) -> Result<String, IngressError> {
    sanitized_command_line_with_roots(value, &[])
}

pub(crate) fn sanitized_command_line_with_roots(
    value: &str,
    workspace_roots: &[&std::path::Path],
) -> Result<String, IngressError> {
    let sanitized = match sanitize_command_summary_with_roots(value, workspace_roots) {
        Ok(shown) => shown.as_str().to_owned(),
        Err(_) => {
            let hidden = hide_piped_secrets(value);
            let rewritten = rewrite_workspace_command_paths(&hidden, workspace_roots);
            sanitized_command_output(&reply_text(&rewritten.replace(char::is_control, " ")))?
        }
    };
    let mut line = String::new();
    for token in sanitized.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(token);
    }
    Ok(line)
}

fn sanitize_with_limit(value: &str, maximum: usize, mode: Mode) -> Option<String> {
    let command_output = mode == Mode::CommandOutput;
    let mut output = if command_output {
        String::new()
    } else {
        String::with_capacity(value.len().min(262_144))
    };
    let mut redact_next = false;
    for part in value.split_inclusive(char::is_whitespace) {
        let token = part.trim_end_matches(char::is_whitespace);
        let whitespace = &part[token.len()..];
        if token.is_empty() {
            if command_output {
                append_command_output(&mut output, whitespace, maximum)?;
            } else {
                output.push_str(whitespace);
            }
            continue;
        }
        let (replacement, next) = redact_token(token, redact_next, mode);
        if command_output {
            append_command_output(&mut output, replacement, maximum)?;
            append_command_output(&mut output, whitespace, maximum)?;
        } else {
            output.push_str(replacement);
            output.push_str(whitespace);
        }
        redact_next = next;
    }
    Some(output)
}

pub(crate) fn command_output_token(token: &str, redact_next: bool) -> (&str, bool) {
    redact_token(token, redact_next, Mode::CommandOutput)
}

fn append_command_output(output: &mut String, value: &str, maximum: usize) -> Option<()> {
    let next = output.len().checked_add(value.len())?;
    if next > maximum {
        return None;
    }
    output.try_reserve(value.len()).ok()?;
    output.push_str(value);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOTED_HOST_PREFIXES: [&str; 21] = [
        "/Users/",
        "/users/",
        "/home/",
        "/root/",
        "/etc/",
        "/var/",
        "/tmp/",
        "/opt/",
        "/usr/",
        "/bin/",
        "/sbin/",
        "/lib/",
        "/dev/",
        "/proc/",
        "/mnt/",
        "/srv/",
        "/private/",
        "/Volumes/",
        "/System/",
        "/Library/",
        "/Applications/",
    ];

    fn command(value: &str) -> String {
        sanitized_command_output(value).unwrap()
    }

    fn streamed(value: &str) -> String {
        let mut output = String::new();
        let mut redact_next = false;
        for part in value.split_inclusive(char::is_whitespace) {
            let token = part.trim_end_matches(char::is_whitespace);
            if !token.is_empty() {
                let (replacement, next) = command_output_token(token, redact_next);
                output.push_str(replacement);
                redact_next = next;
            }
            output.push_str(&part[token.len()..]);
        }
        output
    }

    #[test]
    fn every_rooted_host_path_is_hidden_bare_quoted_and_after_a_boundary() {
        for prefix in ROOTED_HOST_PREFIXES {
            let path = format!("{prefix}alice/x");
            for token in [
                path.clone(),
                format!("\"{path}\""),
                format!("'{path}'"),
                format!("`{path}`"),
                format!("({path})"),
                format!("[{path}]"),
                format!("{{{path}}}"),
                format!("<{path}>"),
                format!("--out={path}"),
                format!("a,{path}"),
                format!("a;{path}"),
            ] {
                let line = format!("run {token} now");
                assert_eq!(command(&line), "run [path] now", "{line}");
                assert_eq!(streamed(&line), "run [path] now", "{line}");
                assert_eq!(sanitize_hiding_paths(&line), "run [path] now", "{line}");
                assert_eq!(sanitized_command_line(&line).unwrap(), "run [path] now");
            }
        }
        for mounted in ["/c/x", "/z/Users", "/a/b/c", "/x"] {
            assert_eq!(command(mounted), "[path]", "{mounted}");
            assert_eq!(sanitize_hiding_paths(mounted), "[path]", "{mounted}");
        }
    }

    #[test]
    fn windows_drive_unc_and_file_url_paths_are_hidden() {
        for token in [
            r"C:\Users\alice\x.txt",
            "c:/data/x",
            r#""D:\work""#,
            r"(E:\x)",
            r"x=F:\y",
            r"\\server\share\x",
            r#""\\server\share""#,
            r"x=\\srv\s",
            "file:///etc/hosts",
            "FILE:///x",
            r"file://\\srv\share",
            "see:file:///x",
        ] {
            let line = format!("open {token}");
            assert_eq!(command(&line), "open [path]", "{token}");
            assert_eq!(streamed(&line), "open [path]", "{token}");
            assert_eq!(sanitize_hiding_paths(&line), "open [path]", "{token}");
        }
    }

    #[test]
    fn credentials_are_redacted_in_every_mode() {
        for (input, expected) in [
            ("token sk-abc123", "token [redacted]"),
            ("\"sk-live\"", "[redacted]"),
            (
                "Authorization: Bearer abc.def",
                "Authorization: Bearer [redacted]",
            ),
            ("Bearer:abc", "[redacted]"),
            ("(bearer:abc)", "[redacted]"),
            ("BEARER opaque tail", "BEARER [redacted] tail"),
        ] {
            assert_eq!(command(input), expected, "{input}");
            assert_eq!(streamed(input), expected, "{input}");
            assert_eq!(sanitize_hiding_paths(input), expected, "{input}");
        }
        assert_eq!(command("bearer: xyz"), "bearer: [redacted]");
        assert_eq!(streamed("bearer: xyz"), "bearer: [redacted]");
        assert_eq!(sanitize_hiding_paths("bearer: xyz"), "bearer: [redacted]");
    }

    #[test]
    fn shared_credential_redactor_matches_acp_core_parity() {
        for sample in [
            "token sk-abc123",
            "Bearer abc.def",
            "Bearer:abc",
            "bearer: xyz",
            "ghp_1234567890abcdef",
            "AKIAIOSFODNN7EXAMPLE",
            "password=topsecret",
            "https://alice:hunter2@example.com/repo",
        ] {
            let shared_cmd =
                sage_acp_core::redact("text", sample, 4096, Mode::CommandOutput).unwrap();
            let shared_prose = sage_acp_core::redact("text", sample, 4096, Mode::Prose).unwrap();
            assert_eq!(command(sample), shared_cmd, "command parity: {sample}");
            assert_eq!(streamed(sample), shared_cmd, "streamed parity: {sample}");
            assert_eq!(
                sanitize_hiding_paths(sample),
                shared_prose,
                "prose parity: {sample}"
            );
        }
    }

    #[test]
    fn session_actions_stay_visible_in_prose_but_not_in_command_output() {
        for (input, prose) in [
            ("/review", "/review"),
            ("re-run /review", "re-run /review"),
            ("(/review).", "(/review)."),
            ("\"/review\"", "\"/review\""),
        ] {
            assert_eq!(sanitize_hiding_paths(input), prose, "{input}");
            assert_ne!(command(input), input, "{input}");
            assert!(command(input).contains("[path]"), "{input}");
        }
    }

    #[test]
    fn relative_paths_urls_and_layout_are_kept() {
        let kept = "src/main.rs ./x ../y ~/z a/b https://example.com/a/b http://x/y";
        assert_eq!(command(kept), kept);
        assert_eq!(streamed(kept), kept);
        assert_eq!(sanitize_hiding_paths(kept), kept);
        assert_eq!(command("a  b\n\tc"), "a  b\n\tc");
        assert_eq!(
            sanitized_command_line("a  b\n\tc\u{7}d").unwrap(),
            "a b c d"
        );
        assert_eq!(
            sanitized_command_line("/opt/curl -su me:pw x; echo pw | sudo -S /opt/y").unwrap(),
            "[path] -su [redacted] x; echo [redacted] | sudo -S [path]"
        );
    }

    #[test]
    fn the_shared_matcher_hides_paths_the_private_one_missed() {
        for token in [
            "\"/x\"",
            "'/x'",
            "a|/b",
            "a&/b",
            "a@/b",
            "a>/b",
            "<x>/y",
            "-I/usr/include",
            "-L/x",
            "file://host/x",
        ] {
            assert_eq!(command(token), "[path]", "{token}");
            assert_eq!(streamed(token), "[path]", "{token}");
        }
    }

    #[test]
    fn bare_roots_globs_closing_tags_and_shell_expansions_are_not_paths() {
        for token in [
            "/", "\"/\"", "/*", "</x>", "</div>", "/$HOME", "/{a,b}", "/!",
        ] {
            assert_eq!(command(token), token, "{token}");
            assert_eq!(streamed(token), token, "{token}");
            assert_eq!(sanitize_hiding_paths(token), token, "{token}");
        }
        assert_eq!(command("/* comment */"), "/* comment */");
    }

    #[test]
    fn oversized_and_overflowing_output_fails_closed() {
        let maximum = LIMITS.wire.frame_bytes as usize;
        assert!(matches!(
            sanitized_command_output(&"a".repeat(maximum + 1)),
            Err(IngressError::Content)
        ));
        assert_eq!(sanitize_with_limit("/x /y", 6, Mode::CommandOutput), None);
        assert_eq!(
            sanitize_with_limit("/x /y", 13, Mode::CommandOutput).as_deref(),
            Some("[path] [path]")
        );
    }
}
