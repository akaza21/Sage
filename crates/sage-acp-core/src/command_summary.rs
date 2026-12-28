use std::{borrow::Cow, path::Path};

#[path = "command_summary/exact.rs"]
mod exact;
mod path_check;
#[path = "command_summary/set_aside.rs"]
mod set_aside;
#[path = "command_summary/token_redaction.rs"]
mod token_redaction;
pub use exact::{
    collapse_windows_path_backslashes, command_with_note, sanitize_permission_command_with_cwd,
    sanitize_permission_command_with_roots, sanitize_permission_cwd,
};

pub use path_check::is_admitted_workspace_path;
use sage_acp_protocol::contract::{ContractError, SafeText};
pub use set_aside::hide_piped_secrets;
use token_redaction::redact_tokens;

pub use crate::redaction::text::is_hidden_format;
use crate::redaction::text::{
    self, Mode,
    credentials::{sensitive_assignment, sensitive_flag, sensitive_key},
    home::HomePrefix,
    paths,
    shell::{ShellToken, shell_tokens},
};

const MAX_COMMAND_BYTES: usize = 65_536;
const COMMAND_FIELD: &str = "permissionCommand";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSummaryError {
    TooLong,
    Undisplayable,
    Hidden,
}

impl From<ContractError> for CommandSummaryError {
    fn from(error: ContractError) -> Self {
        match error {
            ContractError::InvalidLength { .. } => Self::TooLong,
            _ => Self::Hidden,
        }
    }
}

/// Rewrites admitted workspace paths (to `.` or workspace-relative) and home paths (to `~/...`)
/// inside a command line while preserving quotes and leaving outside paths untouched for callers'
/// command-line redaction.
pub fn rewrite_workspace_command_paths<'a>(
    command: &'a str,
    workspace_roots: &[&Path],
) -> Cow<'a, str> {
    let home = HomePrefix::current().map(HomePrefix::as_str);
    let knows_folder = home.is_some() || !workspace_roots.is_empty();
    let rewrite =
        |path: &str| knows_folder.then(|| rewrite_admitted_path(path, workspace_roots, home))?;
    match collapse_windows_path_backslashes(command) {
        Cow::Borrowed(command) => rewrite_command_paths(command, rewrite),
        Cow::Owned(command) => Cow::Owned(rewrite_command_paths(&command, rewrite).into_owned()),
    }
}

fn rewrite_command_paths(
    command: &str,
    rewrite: impl FnMut(&str) -> Option<String>,
) -> Cow<'_, str> {
    shell_tokens(command).map_or(Cow::Borrowed(command), |tokens| {
        rewrite_paths(command, tokens, rewrite)
    })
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
    let neutral = neutral_command(command)?;
    let neutral = hide_piped_secrets(&neutral);
    let normalized = rewrite_workspace_command_paths(&neutral, workspace_roots);
    let redacted = text::redact(
        COMMAND_FIELD,
        &normalized,
        MAX_COMMAND_BYTES,
        Mode::Permission,
    )?;
    let single_line = redacted.replace(['\n', '\r'], " ");
    let tokens = shell_tokens(&single_line).map_err(|_| CommandSummaryError::Hidden)?;
    let shown = redact_tokens(&single_line, tokens);
    SafeText::new(COMMAND_FIELD, shown).map_err(|_| CommandSummaryError::TooLong)
}

fn neutral_command(command: &str) -> Result<String, CommandSummaryError> {
    if command.len() > MAX_COMMAND_BYTES {
        return Err(CommandSummaryError::TooLong);
    }
    if command.contains('\0') {
        return Err(CommandSummaryError::Undisplayable);
    }
    Ok(command
        .chars()
        .filter(|ch| !is_hidden_format(*ch))
        .map(|ch| match ch {
            '\n' | '\r' => ch,
            _ if ch.is_control() => ' ',
            _ => ch,
        })
        .collect())
}

fn rewrite_paths(
    input: &str,
    tokens: Vec<ShellToken>,
    mut rewrite: impl FnMut(&str) -> Option<String>,
) -> Cow<'_, str> {
    let mut output = String::new();
    let mut copied = 0;
    for token in tokens {
        let raw = &input[token.start..token.end];
        if let Some(shown) = rewrite_token(raw, &token.cooked, &mut rewrite) {
            output.extend([&input[copied..token.start], &shown]);
            copied = token.end;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(input);
    }
    output.push_str(&input[copied..]);
    Cow::Owned(output)
}

fn rewrite_token(
    raw: &str,
    cooked: &str,
    rewrite: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    // Handle `flag=path` (e.g. `--manifest-path=C:\repo\Cargo.toml` or
    // `--manifest-path="C:\repo\Cargo.toml"`) without touching sensitive
    // assignments (leave secret-key tokens for redaction). Any other token is a
    // plain or single-pair quoted path. Never fall back to `cooked` and never
    // invent new quotes: mixed/escaped tokens must fail closed to `Hidden`.
    let (flag, (quote, path)) = match raw.split_once('=') {
        Some((flag, value))
            if !flag.is_empty()
                && !sensitive_key(flag)
                && !sensitive_flag(flag)
                && !sensitive_assignment(flag, '=', value) =>
        {
            (&raw[..=flag.len()], admit_raw_path_token(value, None)?)
        }
        _ => ("", admit_raw_path_token(raw, Some(cooked))?),
    };
    paths::absolute_path(path, Mode::Permission)?;
    let shown = rewrite(path)?;
    Some([flag, quote, &shown, quote].concat())
}

fn admit_raw_path_token<'a>(raw: &'a str, cooked: Option<&str>) -> Option<(&'a str, &'a str)> {
    if let Some((quote, inner)) = strip_matching_quotes(raw) {
        // Under POSIX double-quotes, backslashes are escapes; refuse so quoted
        // escapes never change meaning when rewritten.
        let has_escape = quote == "\"" && inner.starts_with('/') && inner.contains('\\');
        return (!has_escape).then_some((quote, inner));
    }
    // Unquoted token: reject any quotes, whitespace, or shell control characters
    // so command separators like `;`, `&&`, `|`, or partial quotes can never be
    // absorbed into a rewritten path token.
    let is_unsafe = |ch: char| ch.is_whitespace() || "'\";&|$`()<>*?[]!#".contains(ch);
    if raw.contains(is_unsafe)
        || (raw.starts_with('/')
            && (raw.contains('\\') || cooked.is_some_and(|cooked| cooked != raw)))
    {
        return None;
    }
    Some(("", raw))
}

fn strip_matching_quotes(value: &str) -> Option<(&str, &str)> {
    ["\"", "'"].into_iter().find_map(|quote| {
        let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
        // Must be ONE matched quote pair with no embedded quote of the same kind
        // and no trailing backslash escaping the closing double quote.
        let is_one_pair = !inner.contains(quote) && (quote == "'" || !inner.ends_with('\\'));
        is_one_pair.then_some((quote, inner))
    })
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
    if let Some(rest) = parsed.below_any(workspace_roots) {
        let joined = rest.join("/");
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
    let home = LexicalPath::parse(home?)?;
    let rest = parsed.below(&home)?;
    Some([&["~"], rest].concat().join("/"))
}

#[derive(Debug)]
struct LexicalPath<'a> {
    drive: Option<u8>,
    segments: Vec<&'a str>,
}

impl<'a> LexicalPath<'a> {
    /// UNC paths (`\\server\share`) and relative paths are never admitted here.
    fn parse(raw: &'a str) -> Option<Self> {
        let path = raw
            .strip_prefix(r"\\?\")
            .or_else(|| raw.strip_prefix("//?/"))
            .unwrap_or(raw);
        let drive = paths::drive(path.as_bytes());
        let (rest, separators): (_, &[char]) = if drive.is_some() {
            (&path[3..], &['\\', '/'])
        } else {
            // Under a POSIX root, `\` is not a path separator.
            let rest = path.strip_prefix('/')?;
            if rest.starts_with('/') {
                return None;
            }
            (rest, &['/'])
        };
        let segments: Vec<&str> = rest
            .split(separators)
            .filter(|segment| !matches!(*segment, "" | "."))
            .collect();
        // Never collapse `..` lexically: a symlink inside the workspace
        // followed by `..` can resolve outside the workspace on disk.
        (!segments.contains(&"..")).then_some(Self { drive, segments })
    }

    fn below(&self, folder: &LexicalPath<'_>) -> Option<&[&'a str]> {
        let (start, rest) = self.segments.split_at_checked(folder.segments.len())?;
        let is_same = start.iter().zip(&folder.segments).all(|(own, other)| {
            own == other || (self.drive.is_some() && own.eq_ignore_ascii_case(other))
        });
        (self.drive == folder.drive && is_same).then_some(rest)
    }

    fn below_any(&self, folders: &[&Path]) -> Option<&[&'a str]> {
        folders
            .iter()
            .find_map(|folder| self.below(&LexicalPath::parse(folder.to_str()?)?))
    }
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
            shown.push_str(&format!("\\u{{{:04X}}}", u32::from(ch)));
        } else {
            shown.push(ch);
        }
        if shown.len() > maximum {
            return Err(CommandSummaryError::TooLong);
        }
    }
    Ok(Cow::Owned(shown))
}
