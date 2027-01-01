//! Windows-safe terminal command formatting for harness install, update, and sign-in (`#1450`).
//!
//! Under Windows's default `Restricted` PowerShell execution policy, bare npm CLI names
//! (`npm`, `claude`, `codex`, `opencode`, `pi`, `gemini`) resolve to `.ps1` shims and fail
//! with `UnauthorizedAccess`. Formatting commands to target `.cmd`/`.exe` launchers (or
//! `& '<resolved-path>'` in PowerShell / `"<resolved-path>"` in `cmd.exe`) works without
//! ever altering or bypassing the user's execution policy.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use super::candidates::find_local_executable_in_path;

const MAX_ENV_VAR_BYTES: usize = 64;
const MAX_CONFIG_DIR_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalShellKind {
    PowerShell,
    Cmd,
    Posix,
}

impl TerminalShellKind {
    pub const fn default_for_host() -> Self {
        if cfg!(windows) {
            Self::PowerShell
        } else {
            Self::Posix
        }
    }

    pub fn from_shell_path(shell_path: Option<&str>, is_windows: bool) -> Self {
        let default = if is_windows {
            Self::PowerShell
        } else {
            Self::Posix
        };
        let Some(raw) = shell_path.map(str::trim).filter(|s| !s.is_empty()) else {
            return default;
        };
        let file = windows_file_name(raw).to_ascii_lowercase();
        let stem = file.strip_suffix(".exe").unwrap_or(&file);
        match stem {
            "powershell" | "pwsh" => Self::PowerShell,
            "cmd" => Self::Cmd,
            "sh" | "bash" | "zsh" | "fish" | "dash" | "ash" | "ksh" => Self::Posix,
            _ => default,
        }
    }
}

/// Formats a harness install, update, or sign-in command for `shell` using the current `PATH`.
pub fn format_harness_terminal_command(
    command: &str,
    resolved_executable: Option<&Path>,
    shell: TerminalShellKind,
) -> String {
    let path_var = std::env::var_os("PATH");
    format_harness_terminal_command_with_path(
        command,
        resolved_executable,
        shell,
        path_var.as_deref(),
    )
}

/// Formats a harness install, update, or sign-in command for `shell` against an explicit `PATH`.
pub fn format_harness_terminal_command_with_path(
    command: &str,
    resolved_executable: Option<&Path>,
    shell: TerminalShellKind,
    path_var: Option<&OsStr>,
) -> String {
    let trimmed = command.trim();
    if trimmed.is_empty() || shell == TerminalShellKind::Posix {
        return trimmed.to_owned();
    }
    let (env_prefix, body) = split_windows_env_prefix(trimmed);
    let formatted_body = format_windows_body(body, resolved_executable, shell, path_var);
    match env_prefix {
        Some((var, val)) => with_config_dir_env(formatted_body, Some(&var), Some(&val), shell),
        None => formatted_body,
    }
}

/// Formats an explicit `StandardAcpAuthOutcome::TerminalLaunch` executable + argv for `shell`.
pub fn format_terminal_launch_command(
    executable: &Path,
    args: &[OsString],
    shell: TerminalShellKind,
) -> String {
    let path_var = std::env::var_os("PATH");
    format_terminal_launch_command_with_path(executable, args, shell, path_var.as_deref())
}

/// Formats an explicit terminal launch executable + argv for `shell` against an explicit `PATH`.
pub fn format_terminal_launch_command_with_path(
    executable: &Path,
    args: &[OsString],
    shell: TerminalShellKind,
    path_var: Option<&OsStr>,
) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    match shell {
        TerminalShellKind::Posix => {
            parts.push(quote_posix_token(&executable.to_string_lossy()));
            for arg in args {
                parts.push(quote_posix_token(&arg.to_string_lossy()));
            }
        }
        TerminalShellKind::PowerShell => {
            let clean = strip_windows_verbatim(&executable.to_string_lossy());
            parts.push(format_windows_executable(
                executable,
                &clean,
                TerminalShellKind::PowerShell,
                path_var,
            ));
            for arg in args {
                parts.push(quote_ps_arg(&arg.to_string_lossy()));
            }
        }
        TerminalShellKind::Cmd => {
            let clean = strip_windows_verbatim(&executable.to_string_lossy());
            parts.push(format_windows_executable(
                executable,
                &clean,
                TerminalShellKind::Cmd,
                path_var,
            ));
            for arg in args {
                parts.push(quote_cmd_arg(&arg.to_string_lossy()));
            }
        }
    }
    parts.join(" ")
}

/// Prefixes `cmd` with a shell-safe environment assignment for `config_dir` when both `env_var`
/// and `config_dir` are valid and free of control characters; returns `cmd` unchanged otherwise.
pub fn with_config_dir_env(
    cmd: String,
    env_var: Option<&str>,
    config_dir: Option<&str>,
    shell: TerminalShellKind,
) -> String {
    let (Some(var), Some(dir)) = (env_var.map(str::trim), config_dir.map(str::trim)) else {
        return cmd;
    };
    if !is_safe_env_var_name(var)
        || dir.is_empty()
        || dir.len() > MAX_CONFIG_DIR_BYTES
        || dir.chars().any(char::is_control)
    {
        return cmd;
    }
    match shell {
        TerminalShellKind::PowerShell => {
            format!("$env:{var}='{}'; {cmd}", escape_ps_single_quoted(dir))
        }
        TerminalShellKind::Cmd => {
            if dir.contains('"') {
                return cmd;
            }
            format!("set \"{var}={dir}\" && {cmd}")
        }
        TerminalShellKind::Posix => {
            format!("{var}='{}' {cmd}", escape_posix_single_quoted(dir))
        }
    }
}

fn format_windows_body(
    body: &str,
    resolved_executable: Option<&Path>,
    shell: TerminalShellKind,
    path_var: Option<&OsStr>,
) -> String {
    let body = body.trim();
    if body.is_empty() {
        return String::new();
    }
    let (head, rest, was_quoted_path) = parse_windows_head_and_rest(body);
    if is_in_memory_powershell_pipeline(&head) {
        return body.to_owned();
    }
    if head.eq_ignore_ascii_case("npm") || head.eq_ignore_ascii_case("npm.cmd") {
        return join_command("npm.cmd", rest);
    }
    if let Some(exe) = resolved_executable {
        let clean = strip_windows_verbatim(&exe.to_string_lossy());
        let exe_stem = strip_windows_exec_ext(windows_file_name(&clean));
        let head_stem = strip_windows_exec_ext(windows_file_name(&head));
        if !exe_stem.is_empty() && head_stem.eq_ignore_ascii_case(exe_stem) {
            let invocation = format_windows_executable(exe, &clean, shell, path_var);
            return join_command(&invocation, rest);
        }
    }
    if was_quoted_path {
        let clean = strip_windows_verbatim(&head);
        let invocation = format_windows_executable(Path::new(&clean), &clean, shell, path_var);
        return join_command(&invocation, rest);
    }
    if let Some(mapped) = fallback_windows_cli_name(&head) {
        return join_command(mapped, rest);
    }
    body.to_owned()
}

fn format_windows_executable(
    executable: &Path,
    clean_exe: &str,
    shell: TerminalShellKind,
    path_var: Option<&OsStr>,
) -> String {
    let basename = windows_file_name(clean_exe);
    if has_windows_launchable_ext(basename)
        && !basename.chars().any(char::is_whitespace)
        && resolves_same_on_path(basename, executable, path_var)
    {
        return basename.to_owned();
    }
    match shell {
        TerminalShellKind::PowerShell => format!("& '{}'", escape_ps_single_quoted(clean_exe)),
        TerminalShellKind::Cmd => format!("\"{clean_exe}\""),
        TerminalShellKind::Posix => quote_posix_token(clean_exe),
    }
}

fn resolves_same_on_path(basename: &str, resolved: &Path, path_var: Option<&OsStr>) -> bool {
    let Some(found) = find_local_executable_in_path(basename, path_var) else {
        return false;
    };
    match (found.canonicalize(), resolved.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn fallback_windows_cli_name(head: &str) -> Option<&'static str> {
    if head.contains(['/', '\\']) {
        return None;
    }
    match head.to_ascii_lowercase().as_str() {
        "claude" => Some("claude.cmd"),
        "codex" => Some("codex.cmd"),
        "opencode" => Some("opencode.cmd"),
        "pi" => Some("pi.cmd"),
        "gemini" => Some("gemini.cmd"),
        "agy" => Some("agy.exe"),
        _ => None,
    }
}

fn is_in_memory_powershell_pipeline(head: &str) -> bool {
    matches!(
        head.to_ascii_lowercase().as_str(),
        "irm" | "iwr" | "invoke-restmethod" | "invoke-webrequest"
    )
}

fn split_windows_env_prefix(input: &str) -> (Option<(String, String)>, &str) {
    if let Some(after_prefix) = input.strip_prefix("$env:")
        && let Some((var, after_eq)) = after_prefix.split_once("='")
        && is_safe_env_var_name(var)
        && let Some((val, rest)) = parse_ps_single_quoted(after_eq)
        && let Some(body) = rest.trim_start().strip_prefix(';')
    {
        return (Some((var.to_owned(), val)), body.trim_start());
    }
    if input.len() > 5 && input[..5].eq_ignore_ascii_case("set \"") {
        let after_set = &input[5..];
        if let Some((assign, after_quote)) = after_set.split_once('"')
            && let Some((var, val)) = assign.split_once('=')
            && is_safe_env_var_name(var)
            && let Some(body) = after_quote.trim_start().strip_prefix("&&")
        {
            return (Some((var.to_owned(), val.to_owned())), body.trim_start());
        }
    }
    (None, input)
}

fn parse_windows_head_and_rest(body: &str) -> (String, &str, bool) {
    if let Some(after_amp) = body.strip_prefix("& '")
        && let Some((path, rest)) = parse_ps_single_quoted(after_amp)
    {
        return (path, rest.trim_start(), true);
    }
    if let Some(after_quote) = body.strip_prefix('"')
        && let Some((path, rest)) = after_quote.split_once('"')
    {
        return (path.to_owned(), rest.trim_start(), true);
    }
    match body.split_once(char::is_whitespace) {
        Some((head, rest)) => (head.to_owned(), rest.trim_start(), false),
        None => (body.to_owned(), "", false),
    }
}

fn parse_ps_single_quoted(after_open: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = after_open.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\'' {
            if let Some(&(_, '\'')) = chars.peek() {
                chars.next();
                out.push('\'');
                continue;
            }
            return Some((out, &after_open[idx + 1..]));
        }
        out.push(ch);
    }
    None
}

fn strip_windows_verbatim(path: &str) -> String {
    if let Some(stripped) = path.strip_prefix(r"\\?\")
        && matches!(stripped.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
    {
        return stripped.to_owned();
    }
    path.to_owned()
}

fn windows_file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn strip_windows_exec_ext(file_name: &str) -> &str {
    let Some((stem, ext)) = file_name.rsplit_once('.') else {
        return file_name;
    };
    if matches!(
        ext.to_ascii_lowercase().as_str(),
        "exe" | "cmd" | "bat" | "ps1"
    ) {
        stem
    } else {
        file_name
    }
}

fn has_windows_launchable_ext(file_name: &str) -> bool {
    file_name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "exe" | "cmd" | "bat"))
}

fn join_command(head: &str, rest: &str) -> String {
    if rest.is_empty() {
        head.to_owned()
    } else {
        format!("{head} {rest}")
    }
}

fn is_safe_env_var_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_ENV_VAR_BYTES
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

fn is_plain_shell_arg(raw: &str) -> bool {
    !raw.is_empty()
        && raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':' | b'@' | b'=' | b'+')
        })
}

fn escape_ps_single_quoted(raw: &str) -> String {
    raw.replace('\'', "''")
}

fn escape_posix_single_quoted(raw: &str) -> String {
    raw.replace('\'', "'\\''")
}

fn quote_posix_token(raw: &str) -> String {
    if is_plain_shell_arg(raw) {
        raw.to_owned()
    } else {
        format!("'{}'", escape_posix_single_quoted(raw))
    }
}

fn quote_ps_arg(raw: &str) -> String {
    if is_plain_shell_arg(raw) {
        raw.to_owned()
    } else {
        format!("'{}'", escape_ps_single_quoted(raw))
    }
}

fn quote_cmd_arg(raw: &str) -> String {
    if is_plain_shell_arg(raw) {
        raw.to_owned()
    } else {
        format!("\"{}\"", raw.replace('"', "\\\""))
    }
}
