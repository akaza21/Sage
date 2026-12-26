use std::{borrow::Cow, path::Path};

use sage_acp_protocol::contract::SafeText;

use super::{
    COMMAND_FIELD, CommandSummaryError, LexicalPath, MAX_COMMAND_BYTES, is_hidden_format,
    neutral_command,
    path_check::{
        has_sensitive_segment, is_admitted_workspace_path, is_forbidden_path_word,
        is_safe_explicit_path,
    },
    redact_tokens, rewrite_admitted_path, rewrite_paths,
    set_aside::{SetAside, hide_piped_secrets},
};
use crate::redaction::text::{
    self, Mode,
    credentials::{contains_token, has_userinfo},
    home::HomePrefix,
    paths,
    shell::card_tokens,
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
    let mut output = String::new();
    let mut copied = 0;
    for (start, _) in input.match_indices(r":\\") {
        let mut before = input[..start].bytes().rev();
        let is_drive = before.next().is_some_and(|byte| byte.is_ascii_alphabetic())
            && before
                .next()
                .is_none_or(|byte| !byte.is_ascii_alphanumeric() && byte != b'\\');
        if start < copied || !is_drive {
            continue;
        }
        let path = &input[start..];
        let path = &path[..path.find(is_path_delimiter).unwrap_or(path.len())];
        output.extend([&input[copied..start], &path.replace(r"\\", r"\")]);
        copied = start + path.len();
    }
    if copied == 0 {
        return Cow::Borrowed(input);
    }
    output.push_str(&input[copied..]);
    Cow::Owned(output)
}

fn is_path_delimiter(character: char) -> bool {
    character.is_ascii_whitespace() || "'\"`;|&<>)]},".contains(character)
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
    let staged = aside.here_texts(unescaped.as_ref(), workspace_roots)?;
    let staged = aside.plain_user_flags(&hide_piped_secrets(&staged));
    if staged
        .split_whitespace()
        .any(|word| is_forbidden_path_word(word, workspace_roots))
    {
        return Err(CommandSummaryError::Hidden);
    }
    let hidden = |_| CommandSummaryError::Hidden;
    let staged = redact_tokens(&staged, card_tokens(&staged).map_err(hidden)?);
    let tokens = card_tokens(&staged).map_err(hidden)?;
    let home = HomePrefix::current().map(HomePrefix::as_str);
    let staged = rewrite_paths(&staged, tokens, |path| {
        if is_admitted_workspace_path(path, workspace_roots) {
            return Some(aside.put(path));
        }
        if let Some(shell) = paths::system_shell_basename(path) {
            return Some(shell.to_owned());
        }
        is_safe_explicit_path(path).then(|| {
            rewrite_admitted_path(path, workspace_roots, home).unwrap_or_else(|| aside.put(path))
        })
    });
    let redacted = text::redact(COMMAND_FIELD, &staged, MAX_COMMAND_BYTES, Mode::Prose)?;
    SafeText::new(COMMAND_FIELD, aside.restore(redacted)).map_err(|_| CommandSummaryError::TooLong)
}

/// Sanitizes a working directory for display in permission approval cards:
/// workspace paths shorten cleanly (`.` or workspace-relative), home paths
/// shorten to `~/...`, safe explicit absolute paths outside workspace/home stay
/// readable with doubled Windows backslashes collapsed, and traversal (`..`),
/// UNC paths, hidden/control characters, or sensitive/secret segments fail closed (`None`).
pub fn sanitize_permission_cwd(cwd: &str, workspace_roots: &[&Path]) -> Option<String> {
    let trimmed = cwd.trim();
    if trimmed.contains(|ch: char| is_hidden_format(ch) || ch.is_control())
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
    Some(
        rewrite_admitted_path(candidate, workspace_roots, home)
            .unwrap_or_else(|| candidate.to_owned()),
    )
}

/// Sanitizes a permission approval command and appends a sanitized working directory
/// (`(cwd: <dir>)` on its own line) whenever `cwd` is present and safe to display.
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
    SafeText::new(COMMAND_FIELD, combined).map_err(|_| CommandSummaryError::TooLong)
}

pub fn command_with_note(command: &str, note: &str) -> String {
    format!("{command}\n({note})")
}
