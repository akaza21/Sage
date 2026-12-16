use std::{borrow::Cow, fmt::Write, path::Path};

#[path = "command_summary/exact.rs"]
mod exact;
pub use exact::{
    collapse_windows_path_backslashes, sanitize_permission_command_with_cwd,
    sanitize_permission_command_with_roots, sanitize_permission_cwd,
};

use sage_acp_protocol::contract::SafeText;

use crate::redaction::text::{
    self, Mode,
    credentials::{
        assigned_auth_marker, attached_short_value, auth_continuation, auth_marker, contains_token,
        has_userinfo, inline_auth, is_sensitive_prose_flag, sensitive_assignment, sensitive_flag,
        sensitive_header, sensitive_header_name, sensitive_key,
    },
    home::HomePrefix,
    paths,
    shell::{ShellTokenError, shell_tokens},
};

const MAX_COMMAND_BYTES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSummaryError {
    TooLong,
    Undisplayable,
    Hidden,
}

pub fn sanitize_command_summary(
    command: &str,
) -> Result<SafeText<MAX_COMMAND_BYTES>, CommandSummaryError> {
    sanitize_command_summary_with_roots(command, &[])
}

/// Rewrites admitted workspace paths (to `.` or workspace-relative) and home paths (to `~/...`)
/// inside a command line while preserving quotes and leaving outside paths untouched for callers'
/// command-line redaction.
pub fn rewrite_workspace_command_paths<'a>(
    command: &'a str,
    workspace_roots: &[&Path],
) -> Cow<'a, str> {
    let unescaped = collapse_windows_path_backslashes(command);
    match rewrite_admitted_command_paths(unescaped.as_ref(), workspace_roots, HomePrefix::current())
    {
        Cow::Owned(rewritten) => Cow::Owned(rewritten),
        Cow::Borrowed(_) => unescaped,
    }
}

/// Sanitizes a shell command for display in approval cards and tool rows.
///
/// Workspace-rooted absolute paths are stripped lexically (zero disk I/O,
/// refusing any `..` segment so symlinks cannot escape the workspace) to `.` or
/// workspace-relative paths while preserving original quotes. Absolute paths strictly inside the current user's
/// home folder are shortened to `~/...`. Any remaining non-workspace, non-home
/// absolute path stays fail-closed (`CommandSummaryError::Hidden`), and all
/// credential/secret scanners remain strictly fail-closed.
pub fn sanitize_command_summary_with_roots(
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
    let normalized =
        rewrite_admitted_command_paths(unescaped.as_ref(), workspace_roots, HomePrefix::current());
    let redacted = text::redact(
        "permissionCommand",
        normalized.as_ref(),
        MAX_COMMAND_BYTES,
        Mode::Permission,
    )
    .map_err(|error| match error {
        sage_acp_protocol::contract::ContractError::InvalidLength { .. } => {
            CommandSummaryError::TooLong
        }
        _ => CommandSummaryError::Hidden,
    })?;
    let shown = redact_tokens(&redacted.replace(['\n', '\r'], " "))
        .map_err(|_| CommandSummaryError::Hidden)?;
    SafeText::new("permissionCommand", shown).map_err(|_| CommandSummaryError::TooLong)
}

fn rewrite_admitted_command_paths<'a>(
    input: &'a str,
    workspace_roots: &[&Path],
    home: Option<&HomePrefix>,
) -> Cow<'a, str> {
    if workspace_roots.is_empty() && home.is_none() {
        return Cow::Borrowed(input);
    }
    let Ok(tokens) = shell_tokens(input) else {
        return Cow::Borrowed(input);
    };
    let home_path = home.map(|prefix| prefix.as_str());
    let mut output = String::new();
    let mut cursor = 0;
    let mut changed = false;
    for token in tokens {
        let raw = &input[token.start..token.end];
        if let Some(rewritten) = rewrite_shell_token(raw, &token.cooked, workspace_roots, home_path)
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

fn rewrite_shell_token(
    raw: &str,
    cooked: &str,
    workspace_roots: &[&Path],
    home: Option<&str>,
) -> Option<String> {
    // Handle `flag=path` (e.g. `--manifest-path=C:\repo\Cargo.toml` or
    // `--manifest-path="C:\repo\Cargo.toml"`) without touching sensitive
    // assignments (leave secret-key tokens for redaction).
    if let Some((prefix, raw_value)) = raw.split_once('=')
        && !prefix.is_empty()
        && !sensitive_key(prefix)
        && !sensitive_flag(prefix)
        && !sensitive_assignment(prefix, '=', raw_value)
    {
        let (val_quote, value) = admit_raw_path_token(raw_value, None)?;
        if paths::absolute_path(value, Mode::Permission).is_some()
            && let Some(rel) = rewrite_admitted_path(value, workspace_roots, home)
        {
            return Some(format_flag_path(prefix, &rel, val_quote));
        }
        return None;
    }
    // Plain or single-pair quoted path token. Never fall back to `cooked` and
    // never invent new quotes: mixed/escaped tokens must fail closed to `Hidden`.
    let (quote, candidate) = admit_raw_path_token(raw, Some(cooked))?;
    paths::absolute_path(candidate, Mode::Permission)?;
    let rel = rewrite_admitted_path(candidate, workspace_roots, home)?;
    Some(match quote {
        Some(q) => format!("{q}{rel}{q}"),
        None => rel,
    })
}

fn admit_raw_path_token<'a>(raw: &'a str, cooked: Option<&str>) -> Option<(Option<char>, &'a str)> {
    if let Some((q, inner)) = strip_matching_quotes(raw) {
        // Under POSIX double-quotes, backslashes are escapes; refuse so quoted
        // escapes never change meaning when rewritten.
        if q == '"' && inner.starts_with('/') && inner.contains('\\') {
            return None;
        }
        return Some((Some(q), inner));
    }
    // Unquoted token: reject any quotes, whitespace, or shell control characters
    // so command separators like `;`, `&&`, `|`, or partial quotes can never be
    // absorbed into a rewritten path token.
    if raw.chars().any(is_unsafe_unquoted_path_char) {
        return None;
    }
    if raw.starts_with('/') {
        if raw.contains('\\') {
            return None;
        }
        if let Some(cooked) = cooked
            && raw != cooked
        {
            return None;
        }
    }
    Some((None, raw))
}

fn is_unsafe_unquoted_path_char(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\'' | '"'
                | ';'
                | '&'
                | '|'
                | '$'
                | '`'
                | '('
                | ')'
                | '<'
                | '>'
                | '*'
                | '?'
                | '['
                | ']'
                | '!'
                | '#'
        )
}

fn strip_matching_quotes(value: &str) -> Option<(char, &str)> {
    let first = value.chars().next()?;
    if !matches!(first, '"' | '\'') || value.len() < 2 || !value.ends_with(first) {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    // Must be ONE matched quote pair with no embedded quote of the same kind
    // and no trailing backslash escaping the closing double quote.
    if inner.contains(first) || (first == '"' && inner.ends_with('\\')) {
        return None;
    }
    Some((first, inner))
}

fn format_flag_path(prefix: &str, path: &str, quote: Option<char>) -> String {
    match quote {
        Some(q) => format!("{prefix}={q}{path}{q}"),
        None => format!("{prefix}={path}"),
    }
}

fn rewrite_admitted_path(
    candidate: &str,
    workspace_roots: &[&Path],
    home: Option<&str>,
) -> Option<String> {
    if let Some(shell_name) = paths::system_shell_basename(candidate) {
        return Some(shell_name.to_owned());
    }
    let parsed = LexicalPath::parse(candidate)?;
    for root in workspace_roots {
        let Some(root_str) = root.to_str() else {
            continue;
        };
        let Some(root_parsed) = LexicalPath::parse(root_str) else {
            continue;
        };
        if let Some(rel) = parsed.strip_strict_prefix(&root_parsed) {
            let joined = rel.join("/");
            return Some(if joined.is_empty() {
                ".".to_owned()
            } else if joined.starts_with(['-', '~']) {
                // Prefix `./` so a workspace entry starting with `-` or `~` never
                // renders as a CLI flag (e.g. `--dry-run`) or home directory (`~`).
                format!("./{joined}")
            } else {
                joined
            });
        }
    }
    if let Some(home_str) = home
        && let Some(home_parsed) = LexicalPath::parse(home_str)
        && let Some(rel) = parsed.strip_strict_prefix(&home_parsed)
    {
        return Some(if rel.is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rel.join("/"))
        });
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
enum LexicalRoot {
    WindowsDrive(u8),
    Posix,
}

#[derive(Debug)]
struct LexicalPath {
    root: LexicalRoot,
    segments: Vec<String>,
}

impl LexicalPath {
    fn parse(raw: &str) -> Option<Self> {
        let stripped = raw
            .strip_prefix("\\\\?\\")
            .or_else(|| raw.strip_prefix("//?/"))
            .unwrap_or(raw);
        let bytes = stripped.as_bytes();
        let (root, rest) = if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            (
                LexicalRoot::WindowsDrive(bytes[0].to_ascii_lowercase()),
                &stripped[3..],
            )
        } else if bytes.starts_with(b"/") && !bytes.starts_with(b"//") {
            (LexicalRoot::Posix, &stripped[1..])
        } else {
            // UNC paths (`\\server\share`) and relative paths are never admitted here.
            return None;
        };
        let mut segments = Vec::new();
        let parts: Box<dyn Iterator<Item = &str>> = match root {
            LexicalRoot::WindowsDrive(_) => Box::new(rest.split(['\\', '/'])),
            // Under a POSIX root, `\` is not a path separator.
            LexicalRoot::Posix => Box::new(rest.split('/')),
        };
        for part in parts {
            match part {
                "" | "." => continue,
                // Never collapse `..` lexically: a symlink inside the workspace
                // followed by `..` can resolve outside the workspace on disk.
                ".." => return None,
                normal => segments.push(normal.to_owned()),
            }
        }
        Some(Self { root, segments })
    }

    fn strip_strict_prefix(&self, prefix: &Self) -> Option<&[String]> {
        if self.root != prefix.root || self.segments.len() < prefix.segments.len() {
            return None;
        }
        let case_insensitive = matches!(self.root, LexicalRoot::WindowsDrive(_));
        let matches_prefix =
            self.segments
                .iter()
                .zip(prefix.segments.iter())
                .all(|(cand, root)| {
                    if case_insensitive {
                        cand.eq_ignore_ascii_case(root)
                    } else {
                        cand == root
                    }
                });
        matches_prefix.then_some(&self.segments[prefix.segments.len()..])
    }
}

fn redact_tokens(input: &str) -> Result<String, ShellTokenError> {
    let tokens = shell_tokens(input)?;
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut redact_next = false;
    let mut header_name_waiting = false;
    let mut sensitive_key_waiting = false;
    let mut password_cli_context = false;
    let mut archive_upper_p_context = false;
    for token in tokens {
        output.push_str(&input[cursor..token.start]);
        let cooked = token.cooked.as_str();
        if matches!(cooked, ";" | "&&" | "||" | "|" | "&") {
            password_cli_context = false;
            archive_upper_p_context = false;
        }
        if redact_next && cooked == "<" {
            output.push_str(&input[token.start..token.end]);
            cursor = token.end;
            continue;
        }
        let lower = cooked.to_ascii_lowercase();
        let header =
            sensitive_header(&lower, Mode::Permission) || (header_name_waiting && lower == ":");
        let spaced_assignment = sensitive_key_waiting && cooked == "=";
        let auth_marker = auth_marker(&lower, Mode::Permission);
        let inline_auth = inline_auth(&lower);
        let assigned = cooked.split_once('=').is_some_and(|(key, value)| {
            sensitive_assignment(key, '=', value) || sensitive_flag(key)
        });
        let attached = attached_short_value(cooked);
        let separated_flag = is_sensitive_prose_flag(cooked)
            || (password_cli_context && cooked == "-p")
            || (archive_upper_p_context && cooked == "-P");
        let known_secret = contains_token(cooked) || has_userinfo(cooked);
        let redact = redact_next || header || assigned || attached || inline_auth || known_secret;
        output.push_str(if redact {
            "[redacted]"
        } else {
            &input[token.start..token.end]
        });
        if crate::redaction::text::secrets::is_archive_upper_p_cli(cooked) {
            password_cli_context = true;
            archive_upper_p_context = true;
        } else if crate::redaction::text::secrets::is_password_cli_or_user_flag(cooked) {
            password_cli_context = true;
        }
        redact_next = (separated_flag && !assigned)
            || auth_marker
            || (header && lower.ends_with(':'))
            || (assigned && assigned_auth_marker(&lower, Mode::Permission))
            || spaced_assignment;
        if redact && auth_continuation(&lower, Mode::Permission) {
            redact_next = true;
        }
        header_name_waiting = sensitive_header_name(&lower, Mode::Permission);
        sensitive_key_waiting = sensitive_key(cooked) || sensitive_flag(cooked);
        cursor = token.end;
    }
    output.push_str(&input[cursor..]);
    Ok(output)
}

pub fn is_hidden_format(ch: char) -> bool {
    matches!(ch,
        '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
    )
}

pub fn escape_hidden_format(
    input: &str,
    maximum: usize,
) -> Result<Cow<'_, str>, CommandSummaryError> {
    if input.len() > maximum {
        return Err(CommandSummaryError::TooLong);
    }
    if !input.chars().any(is_hidden_format) {
        return Ok(Cow::Borrowed(input));
    }
    let mut shown = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_hidden_format(ch) {
            write!(shown, "\\u{{{:04X}}}", u32::from(ch)).expect("write to string");
        } else {
            shown.push(ch);
        }
        if shown.len() > maximum {
            return Err(CommandSummaryError::TooLong);
        }
    }
    Ok(Cow::Owned(shown))
}
