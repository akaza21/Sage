use std::{borrow::Cow, path::Path};

use sage_acp_protocol::contract::SafeText;

use super::{
    CommandSummaryError, LexicalPath, MAX_COMMAND_BYTES, admit_raw_path_token, format_flag_path,
    is_hidden_format, redact_tokens, rewrite_admitted_path,
};
use crate::redaction::text::{
    self, Mode,
    credentials::{
        contains_token, has_userinfo, sensitive_assignment, sensitive_flag, sensitive_key,
    },
    home::HomePrefix,
    paths,
    shell::shell_tokens,
};

impl CommandSummaryError {
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::TooLong => "command too long to display",
            Self::Undisplayable => "command cannot be displayed safely",
            Self::Hidden => {
                "command hidden: contains content Sage will not display; review before approving"
            }
        }
    }
}

/// Collapses doubled Windows path backslashes (e.g. `D:\\Sage` -> `D:\Sage`,
/// `C:\\Users\\Alice\\repo` -> `C:\Users\Alice\repo`) while leaving UNC paths
/// (`\\server\share`), extended prefixes (`\\?\C:\...`), and non-path escapes untouched.
pub fn collapse_windows_path_backslashes(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let mut out: Option<String> = None;
    let mut i = 0;
    let mut copied = 0;
    while i + 3 < bytes.len() {
        let at_boundary =
            i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'\\');
        if at_boundary
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && bytes[i + 2] == b'\\'
            && bytes[i + 3] == b'\\'
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(input.len()));
            buf.push_str(&input[copied..i + 2]);
            let mut j = i + 2;
            while j < bytes.len() && !is_path_delimiter(bytes[j]) {
                if bytes[j] == b'\\' && bytes.get(j + 1) == Some(&b'\\') {
                    buf.push('\\');
                    j += 2;
                } else {
                    let ch = input[j..].chars().next().expect("valid utf8");
                    buf.push(ch);
                    j += ch.len_utf8();
                }
            }
            copied = j;
            i = j;
        } else {
            i += 1;
        }
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&input[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(input),
    }
}

fn is_path_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'\'' | b'"' | b'`' | b';' | b'|' | b'&' | b'<' | b'>' | b')' | b']' | b'}' | b','
        )
}

/// Sanitizes a shell command for permission approval cards while preserving exact
/// workspace-rooted paths and safe explicit user-specified paths (e.g.
/// `git -C D:\Sage log --oneline -3` or `git -C D:\OtherRepo status`), shortening
/// well-known system shell executables to their basename and home paths to `~/...`,
/// collapsing doubled Windows backslashes, failing closed on traversal (`..`), UNC
/// paths, sensitive/secret paths, and redacting all secrets.
pub fn sanitize_permission_command_with_roots(
    command: &str,
    workspace_roots: &[&Path],
) -> Result<SafeText<MAX_COMMAND_BYTES>, CommandSummaryError> {
    if command.len() > MAX_COMMAND_BYTES {
        return Err(CommandSummaryError::TooLong);
    }
    if command.contains('\0') {
        return Err(CommandSummaryError::Undisplayable);
    }
    let neutral: String = command
        .chars()
        .filter_map(|ch| {
            if is_hidden_format(ch) {
                None
            } else if ch.is_control() && !matches!(ch, '\n' | '\r') {
                Some(' ')
            } else {
                Some(ch)
            }
        })
        .collect();
    let unescaped = collapse_windows_path_backslashes(&neutral);
    if has_forbidden_permission_path(unescaped.as_ref(), workspace_roots) {
        return Err(CommandSummaryError::Hidden);
    }
    let (staged, restored_paths) =
        stage_exact_workspace_paths(unescaped.as_ref(), workspace_roots, HomePrefix::current());
    let redacted = text::redact(
        "permissionCommand",
        staged.as_ref(),
        MAX_COMMAND_BYTES,
        Mode::Prose,
    )
    .map_err(|error| match error {
        sage_acp_protocol::contract::ContractError::InvalidLength { .. } => {
            CommandSummaryError::TooLong
        }
        _ => CommandSummaryError::Hidden,
    })?;
    let mut single_line = redacted.replace(['\n', '\r'], " ");
    for (marker, exact_path) in restored_paths {
        single_line = single_line.replace(&marker, &exact_path);
    }
    // R1/R3 (P2-1): run token redaction AFTER restoring staged command paths (e.g. `/usr/bin/sshpass`)
    // so password-flag detection sees the real executable name, and fail closed to `Hidden` on parse error.
    let shown = redact_tokens(&single_line).map_err(|_| CommandSummaryError::Hidden)?;
    if shown.len() > MAX_COMMAND_BYTES {
        return Err(CommandSummaryError::TooLong);
    }
    SafeText::new("permissionCommand", shown).map_err(|_| CommandSummaryError::TooLong)
}

/// Fails closed (`Hidden`) only when a command explicitly references a UNC path,
/// an absolute path with `..` traversal, or an outside absolute path containing a
/// sensitive segment (`.env`, `.ssh`, `secret`, etc.). Benign commands with Windows
/// `/c` flags, `2>/dev/null`, or PowerShell quotes stay visible with only secret spans masked.
fn has_forbidden_permission_path(input: &str, workspace_roots: &[&Path]) -> bool {
    if input.contains("<<")
        || input.contains("@'")
        || input.contains("@\"")
        || has_unbalanced_quotes(input)
    {
        return true;
    }
    for raw in input.split_whitespace() {
        let candidate = raw
            .split_once('=')
            .map_or(raw, |(_, v)| v)
            .trim_matches(['"', '\'', '`', '(', ')', ';', ',', '|', '&']);
        if candidate.is_empty() {
            continue;
        }
        if candidate.starts_with(r"\\") && !candidate.starts_with(r"\\?\") {
            return true;
        }
        let lower = candidate.to_ascii_lowercase();
        if lower.starts_with("file:") {
            return true;
        }
        if let Some((prefix, rest)) = candidate.split_once(':')
            && prefix.len() > 1
            && rest.starts_with('/')
            && !matches!(prefix.to_ascii_lowercase().as_str(), "http" | "https")
        {
            return true;
        }
        let is_drive_abs = candidate.len() >= 3
            && candidate.as_bytes()[0].is_ascii_alphabetic()
            && candidate.as_bytes()[1] == b':'
            && matches!(candidate.as_bytes()[2], b'\\' | b'/');
        let is_posix_abs = candidate.starts_with('/') && candidate[1..].contains('/');
        if !is_drive_abs && !is_posix_abs {
            continue;
        }
        if candidate.split(['\\', '/']).any(|seg| seg == "..") {
            return true;
        }
        if !is_admitted_workspace_path(candidate, workspace_roots)
            && !is_safe_explicit_path(candidate)
        {
            return true;
        }
    }
    false
}

fn has_unbalanced_quotes(input: &str) -> bool {
    let mut active: Option<char> = None;
    let mut prev_backslash = false;
    for ch in input.chars() {
        if let Some(q) = active {
            if ch == q && !(q == '"' && prev_backslash) {
                active = None;
            }
        } else if matches!(ch, '"' | '\'') && !prev_backslash {
            active = Some(ch);
        }
        prev_backslash = ch == '\\' && !prev_backslash;
    }
    active.is_some()
}

/// Sanitizes a working directory for display in permission approval cards:
/// workspace paths shorten cleanly (`.` or workspace-relative), home paths
/// shorten to `~/...`, safe explicit absolute paths outside workspace/home stay
/// readable with doubled Windows backslashes collapsed, and traversal (`..`),
/// UNC paths, hidden/control characters, or sensitive/secret segments fail closed (`None`).
pub fn sanitize_permission_cwd(cwd: &str, workspace_roots: &[&Path]) -> Option<String> {
    let trimmed = cwd.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed
            .chars()
            .any(|ch| is_hidden_format(ch) || ch.is_control())
        || contains_token(trimmed)
        || has_userinfo(trimmed)
    {
        return None;
    }
    let unescaped = collapse_windows_path_backslashes(trimmed);
    let candidate = unescaped.as_ref();
    let parsed = LexicalPath::parse(candidate)?;
    if has_sensitive_segment(&parsed) {
        return None;
    }
    let home = HomePrefix::current().map(HomePrefix::as_str);
    if let Some(shortened) = rewrite_admitted_path(candidate, workspace_roots, home) {
        return Some(shortened);
    }
    Some(candidate.to_owned())
}

/// Sanitizes a permission approval command and appends a sanitized working directory
/// (`<cmd> (cwd: <dir>)`) whenever `cwd` is present and safe to display.
pub fn sanitize_permission_command_with_cwd(
    command: &str,
    cwd: Option<&str>,
    workspace_roots: &[&Path],
) -> Result<SafeText<MAX_COMMAND_BYTES>, CommandSummaryError> {
    let shown = sanitize_permission_command_with_roots(command, workspace_roots)?;
    let Some(dir) = cwd.and_then(|dir| sanitize_permission_cwd(dir, workspace_roots)) else {
        return Ok(shown);
    };
    let combined = format!("{} (cwd: {})", shown.as_str(), dir);
    if combined.len() > MAX_COMMAND_BYTES {
        return Err(CommandSummaryError::TooLong);
    }
    SafeText::new("permissionCommand", combined).map_err(|_| CommandSummaryError::TooLong)
}

fn is_sensitive_path_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".ssh"
            | ".gnupg"
            | ".aws"
            | ".kube"
            | ".docker"
            | ".npmrc"
            | ".netrc"
            | ".pypirc"
            | ".git-credentials"
            | ".env"
            | "shadow"
            | "passwd"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
            | "ntds.dit"
            | "sam"
    ) || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with(".kdbx")
    {
        return true;
    }
    [
        "secret",
        "password",
        "credential",
        "private_key",
        "private-key",
        "apikey",
        "api_key",
        "api-key",
        "token",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn has_sensitive_segment(parsed: &LexicalPath) -> bool {
    parsed
        .segments
        .iter()
        .any(|seg| is_sensitive_path_segment(seg))
}

fn is_safe_explicit_path(candidate: &str) -> bool {
    if contains_token(candidate) || has_userinfo(candidate) {
        return false;
    }
    let Some(parsed) = LexicalPath::parse(candidate) else {
        return false;
    };
    !has_sensitive_segment(&parsed)
}

fn is_admitted_workspace_path(candidate: &str, workspace_roots: &[&Path]) -> bool {
    if contains_token(candidate) || has_userinfo(candidate) {
        return false;
    }
    let Some(parsed) = LexicalPath::parse(candidate) else {
        return false;
    };
    workspace_roots.iter().any(|root| {
        root.to_str()
            .and_then(LexicalPath::parse)
            .is_some_and(|root_parsed| parsed.strip_strict_prefix(&root_parsed).is_some())
    })
}

fn stage_exact_workspace_paths<'a>(
    input: &'a str,
    workspace_roots: &[&Path],
    home: Option<&HomePrefix>,
) -> (Cow<'a, str>, Vec<(String, String)>) {
    let Ok(tokens) = shell_tokens(input) else {
        return (Cow::Borrowed(input), Vec::new());
    };
    let home_path = home.map(HomePrefix::as_str);
    let mut output = String::new();
    let mut cursor = 0;
    let mut changed = false;
    let mut restored = Vec::new();
    let mut next_marker = |exact: String| -> String {
        let mut idx = restored.len();
        let marker = loop {
            let candidate = format!("sagewspath{idx}marker");
            if !input.contains(&candidate) {
                break candidate;
            }
            idx += 1;
        };
        restored.push((marker.clone(), exact));
        marker
    };
    for token in tokens {
        let raw = &input[token.start..token.end];
        let replacement = stage_shell_token(
            raw,
            &token.cooked,
            workspace_roots,
            home_path,
            &mut next_marker,
        );
        if let Some(rewritten) = replacement {
            if !changed {
                output.reserve(input.len());
                changed = true;
            }
            output.push_str(&input[cursor..token.start]);
            output.push_str(&rewritten);
            cursor = token.end;
        }
    }
    if !changed {
        return (Cow::Borrowed(input), restored);
    }
    output.push_str(&input[cursor..]);
    (Cow::Owned(output), restored)
}

fn stage_shell_token(
    raw: &str,
    cooked: &str,
    workspace_roots: &[&Path],
    home: Option<&str>,
    next_marker: &mut impl FnMut(String) -> String,
) -> Option<String> {
    if let Some((prefix, raw_value)) = raw.split_once('=')
        && !prefix.is_empty()
        && !sensitive_key(prefix)
        && !sensitive_flag(prefix)
        && !sensitive_assignment(prefix, '=', raw_value)
    {
        let (val_quote, value) = admit_raw_path_token(raw_value, None)?;
        if paths::absolute_path(value, Mode::Permission).is_some() {
            if is_admitted_workspace_path(value, workspace_roots) {
                let marker = next_marker(value.to_owned());
                return Some(format_flag_path(prefix, &marker, val_quote));
            }
            if let Some(shell_name) = paths::system_shell_basename(value) {
                return Some(format_flag_path(prefix, shell_name, val_quote));
            }
            if is_safe_explicit_path(value) {
                if let Some(rel) = rewrite_admitted_path(value, workspace_roots, home) {
                    return Some(format_flag_path(prefix, &rel, val_quote));
                }
                let marker = next_marker(value.to_owned());
                return Some(format_flag_path(prefix, &marker, val_quote));
            }
        }
        return None;
    }
    let (quote, candidate) = admit_raw_path_token(raw, Some(cooked))?;
    paths::absolute_path(candidate, Mode::Permission)?;
    let shown = if is_admitted_workspace_path(candidate, workspace_roots) {
        next_marker(candidate.to_owned())
    } else if let Some(shell_name) = paths::system_shell_basename(candidate) {
        shell_name.to_owned()
    } else if is_safe_explicit_path(candidate) {
        rewrite_admitted_path(candidate, workspace_roots, home)
            .unwrap_or_else(|| next_marker(candidate.to_owned()))
    } else {
        return None;
    };
    Some(match quote {
        Some(q) => format!("{q}{shown}{q}"),
        None => shown,
    })
}
