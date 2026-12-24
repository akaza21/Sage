use std::{borrow::Cow, path::Path};

use sage_acp_protocol::contract::SafeText;

use super::{
    CommandSummaryError, LexicalPath, MAX_COMMAND_BYTES, admit_raw_path_token, format_flag_path,
    is_hidden_format, neutral_command, redact_tokens, rewrite_admitted_path, set_aside::SetAside,
};
use crate::redaction::text::{
    self, Mode,
    credentials::{
        contains_token, has_userinfo, sensitive_assignment, sensitive_flag, sensitive_key,
    },
    home::HomePrefix,
    paths,
    shell::{ShellToken, card_tokens},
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
    let neutral = neutral_command(command)?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let unescaped = collapse_windows_path_backslashes(&neutral);
    let mut aside = SetAside::new(unescaped.as_ref());
    let flagged = aside.plain_user_flags(unescaped.as_ref());
    let staged = aside.here_texts(&flagged, workspace_roots)?;
    if staged
        .split_whitespace()
        .any(|word| is_forbidden_path_word(word, workspace_roots))
    {
        return Err(CommandSummaryError::Hidden);
    }
    let hidden = |_| CommandSummaryError::Hidden;
    let staged = redact_tokens(&staged, card_tokens(&staged).map_err(hidden)?);
    let tokens = card_tokens(&staged).map_err(hidden)?;
    let staged = stage_exact_workspace_paths(
        &staged,
        tokens,
        workspace_roots,
        HomePrefix::current(),
        &mut aside,
    );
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
    SafeText::new("permissionCommand", aside.restore(redacted))
        .map_err(|_| CommandSummaryError::TooLong)
}

/// Whether a word names a UNC path, an absolute path with `..` traversal, or an outside
/// absolute path containing a sensitive segment (`.env`, `.ssh`, `secret`, etc.).
pub(super) fn is_forbidden_path_word(raw: &str, workspace_roots: &[&Path]) -> bool {
    let candidate = raw
        .split_once('=')
        .map_or(raw, |(_, v)| v)
        .trim_matches(['"', '\'', '`', '(', ')', ';', ',', '|', '&']);
    if candidate.is_empty() {
        return false;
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
        return false;
    }
    if candidate.split(['\\', '/']).any(|seg| seg == "..") {
        return true;
    }
    !is_admitted_workspace_path(candidate, workspace_roots) && !is_safe_explicit_path(candidate)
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
    let combined = command_with_note(shown.as_str(), &format!("cwd: {dir}"));
    if combined.len() > MAX_COMMAND_BYTES {
        return Err(CommandSummaryError::TooLong);
    }
    SafeText::new("permissionCommand", combined).map_err(|_| CommandSummaryError::TooLong)
}

pub fn command_with_note(command: &str, note: &str) -> String {
    let gap = if command.contains('\n') { '\n' } else { ' ' };
    format!("{command}{gap}({note})")
}

pub(super) fn is_sensitive_path_segment(segment: &str) -> bool {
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
    tokens: Vec<ShellToken>,
    workspace_roots: &[&Path],
    home: Option<&HomePrefix>,
    aside: &mut SetAside<'_>,
) -> Cow<'a, str> {
    let home_path = home.map(HomePrefix::as_str);
    let mut output = String::new();
    let mut cursor = 0;
    let mut changed = false;
    for token in tokens {
        let raw = &input[token.start..token.end];
        if let Some(rewritten) =
            stage_shell_token(raw, &token.cooked, workspace_roots, home_path, aside)
        {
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
        return Cow::Borrowed(input);
    }
    output.push_str(&input[cursor..]);
    Cow::Owned(output)
}

fn stage_shell_token(
    raw: &str,
    cooked: &str,
    workspace_roots: &[&Path],
    home: Option<&str>,
    aside: &mut SetAside<'_>,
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
                let marker = aside.put(value);
                return Some(format_flag_path(prefix, &marker, val_quote));
            }
            if let Some(shell_name) = paths::system_shell_basename(value) {
                return Some(format_flag_path(prefix, shell_name, val_quote));
            }
            if is_safe_explicit_path(value) {
                if let Some(rel) = rewrite_admitted_path(value, workspace_roots, home) {
                    return Some(format_flag_path(prefix, &rel, val_quote));
                }
                let marker = aside.put(value);
                return Some(format_flag_path(prefix, &marker, val_quote));
            }
        }
        return None;
    }
    let (quote, candidate) = admit_raw_path_token(raw, Some(cooked))?;
    paths::absolute_path(candidate, Mode::Permission)?;
    let shown = if is_admitted_workspace_path(candidate, workspace_roots) {
        aside.put(candidate)
    } else if let Some(shell_name) = paths::system_shell_basename(candidate) {
        shell_name.to_owned()
    } else if is_safe_explicit_path(candidate) {
        rewrite_admitted_path(candidate, workspace_roots, home)
            .unwrap_or_else(|| aside.put(candidate))
    } else {
        return None;
    };
    Some(match quote {
        Some(q) => format!("{q}{shown}{q}"),
        None => shown,
    })
}
