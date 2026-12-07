use sage_core::limits::{COMMAND_OUTPUT_REDACTION_BYTES, LIMITS};

use super::IngressError;
use sage_acp_core::redaction::text::{Mode, paths::absolute_path, reply_text};
use sage_acp_core::sanitize::sanitized_content_output;

pub(crate) fn sanitize(value: &str) -> String {
    reply_text(value)
}

pub(crate) fn sanitize_tool_text(value: &str) -> String {
    sanitized_content_output(value).unwrap_or_else(|_| "[redacted]".to_owned())
}

pub(crate) fn sanitize_hiding_paths(value: &str) -> String {
    sanitize_with_limit(value, usize::MAX, false).unwrap_or_default()
}

pub(crate) fn sanitized_command_output(value: &str) -> Result<String, IngressError> {
    let maximum_input = LIMITS.wire.frame_bytes as usize;
    if value.len() > maximum_input {
        return Err(IngressError::Content);
    }
    sanitize_with_limit(
        value,
        maximum_input.saturating_mul(COMMAND_OUTPUT_REDACTION_BYTES),
        true,
    )
    .ok_or(IngressError::Content)
}

pub(crate) fn sanitized_command_line(value: &str) -> Result<String, IngressError> {
    let flattened: String = value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let sanitized = sanitized_command_output(&flattened)?;
    let mut line = String::new();
    for token in sanitized.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(token);
    }
    Ok(line)
}

fn sanitize_with_limit(value: &str, maximum: usize, command_output: bool) -> Option<String> {
    let mut output = if command_output {
        String::new()
    } else {
        String::with_capacity(value.len().min(262_144))
    };
    let mut redact_next = false;
    for part in value.split_inclusive(char::is_whitespace) {
        let token = part.trim_end_matches(char::is_whitespace);
        let whitespace = &part[token.len()..];
        if command_output && token.is_empty() {
            append_command_output(&mut output, whitespace, maximum)?;
            continue;
        }
        if command_output {
            let (replacement, command_output_next) = command_output_token(token, redact_next);
            append_command_output(&mut output, replacement, maximum)?;
            append_command_output(&mut output, whitespace, maximum)?;
            redact_next = command_output_next;
        } else {
            let bare = token.trim_matches(command_output_trim_character);
            let embedded_bearer = bare
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer:"));
            let replacement = if redact_next || embedded_bearer || bare.contains("sk-") {
                "[redacted]"
            } else if absolute_path(token, Mode::Prose).is_some() {
                "[path]"
            } else {
                token
            };
            output.push_str(replacement);
            output.push_str(whitespace);
            redact_next = bare.eq_ignore_ascii_case("bearer");
        }
    }
    Some(output)
}

pub(crate) fn command_output_token(token: &str, redact_next: bool) -> (&str, bool) {
    let bare = token.trim_matches(command_output_trim_character);
    let embedded_bearer = bare
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer:"));
    let replacement = if redact_next || embedded_bearer || bare.contains("sk-") {
        "[redacted]"
    } else if absolute_path(token, Mode::CommandOutput).is_some() {
        "[path]"
    } else {
        token
    };
    (
        replacement,
        bare.eq_ignore_ascii_case("bearer") || bare.eq_ignore_ascii_case("bearer:"),
    )
}

fn command_output_trim_character(character: char) -> bool {
    matches!(
        character,
        '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';'
    )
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
        assert_eq!(command("bearer: xyz"), "[redacted] [redacted]");
        assert_eq!(streamed("bearer: xyz"), "[redacted] [redacted]");
        assert_eq!(sanitize_hiding_paths("bearer: xyz"), "[redacted] xyz");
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
        assert_eq!(sanitize_with_limit("/x /y", 6, true), None);
        assert_eq!(
            sanitize_with_limit("/x /y", 13, true).as_deref(),
            Some("[path] [path]")
        );
    }
}
