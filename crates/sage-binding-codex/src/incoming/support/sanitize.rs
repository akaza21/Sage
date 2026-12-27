use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};

use super::IngressError;
use sage_acp_core::{
    Mode, hide_piped_secrets, redact_token, rewrite_workspace_command_paths,
    sanitize_command_summary_with_roots, sanitized_content_output, strict_text, without_zeros,
};

pub(crate) fn sanitize(value: &str) -> String {
    strict_text(value)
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
        &without_zeros(value),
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
            sanitized_command_output(&strict_text(&rewritten.replace(char::is_control, " ")))?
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
    fn host_paths_are_hidden_in_every_mode_however_they_are_wrapped() {
        let rooted = ["/home/alice/x", "/Users/alice/x", "/etc/hosts", "/x"].map(str::to_owned);
        let wrapped = ["\"/x\"", "`/x`", "(/x)", "--out=/x", "a,/x"].map(str::to_owned);
        let windows = [
            r"C:\Users\alice\x.txt",
            "c:/data/x",
            r#""D:\work""#,
            r"x=F:\y",
            r"\\server\share\x",
            "file:///etc/hosts",
            r"file://\\srv\share",
        ]
        .map(str::to_owned);
        for path in rooted.iter().chain(&wrapped).chain(&windows) {
            let line = format!("open {path} now");
            assert_eq!(command(&line), "open [path] now", "{path}");
            assert_eq!(streamed(&line), "open [path] now", "{path}");
            assert_eq!(sanitize_hiding_paths(&line), "open [path] now", "{path}");
        }
        for path in ["a|/b", "a>/b", "-I/usr/include", "file://host/x"] {
            assert_eq!(command(path), "[path]", "{path}");
            assert_eq!(streamed(path), "[path]", "{path}");
        }
    }

    #[test]
    fn credentials_are_redacted_in_every_mode() {
        for (input, expected) in [
            ("token sk-abc123", "token [redacted]"),
            (
                "Authorization: Bearer abc.def",
                "Authorization: Bearer [redacted]",
            ),
            ("(bearer:abc)", "[redacted]"),
            ("BEARER opaque tail", "BEARER [redacted] tail"),
            ("bearer: xyz", "bearer: [redacted]"),
            ("ghp_1234567890abcdef", "[redacted]"),
            ("AKIAIOSFODNN7EXAMPLE", "[redacted]"),
        ] {
            assert_eq!(command(input), expected, "{input}");
            assert_eq!(streamed(input), expected, "{input}");
            assert_eq!(sanitize_hiding_paths(input), expected, "{input}");
        }
    }

    #[test]
    fn harmless_text_and_layout_are_kept() {
        for kept in [
            "src/main.rs ./x ../y ~/z a/b https://example.com/a/b",
            "a  b\n\tc",
            "/ /* </div> /$HOME /{a,b} /!",
        ] {
            assert_eq!(command(kept), kept);
            assert_eq!(streamed(kept), kept);
            assert_eq!(sanitize_hiding_paths(kept), kept);
        }
        assert_eq!(sanitize_hiding_paths("re-run /review"), "re-run /review");
        assert_eq!(command("re-run /review"), "re-run [path]");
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
    fn oversized_and_overflowing_output_fails_closed() {
        let maximum = LIMITS.wire.frame_bytes as usize;
        assert!(matches!(
            sanitized_command_output(&"a".repeat(maximum + 1)),
            Err(IngressError::Content)
        ));
        assert_eq!(sanitize_with_limit("/x /y", 6, Mode::CommandOutput), None);
    }
}
