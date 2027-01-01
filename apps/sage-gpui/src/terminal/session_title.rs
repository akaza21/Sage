//! Shell command re-formatting, Device Name title rewriting, hostname lookup, and bounded
//! PowerShell `.ps1` execution-policy hint detection for integrated terminal tabs (`#1450`).

use std::path::Path;
use std::time::{Duration, Instant};

use sage_host_protocol::id::HostId;

use crate::state::{PendingTerminalCommand, WorkbenchState};

const MAX_PS1_TAIL_BYTES: usize = 1024;
const PS1_HINT_COOLDOWN: Duration = Duration::from_secs(10);
const PS1_POLICY_PHRASE: &str =
    "cannot be loaded because running scripts is disabled on this system";

#[derive(Default)]
pub(in crate::terminal) struct Ps1HintTracker {
    tail: String,
    last_hint_at: Option<Instant>,
}

impl Ps1HintTracker {
    pub(in crate::terminal) fn push(&mut self, bytes: &[u8]) -> Option<String> {
        let chunk = String::from_utf8_lossy(bytes);
        self.tail.push_str(&chunk);
        if self.tail.len() > MAX_PS1_TAIL_BYTES {
            let mut start = self.tail.len() - MAX_PS1_TAIL_BYTES;
            while start < self.tail.len() && !self.tail.is_char_boundary(start) {
                start += 1;
            }
            self.tail.drain(..start);
        }
        let hint = detect_powershell_ps1_policy_block(&self.tail)?;
        self.tail.clear();
        let now = Instant::now();
        let cooled = self
            .last_hint_at
            .is_none_or(|last| now.saturating_duration_since(last) >= PS1_HINT_COOLDOWN);
        cooled.then(|| {
            self.last_hint_at = Some(now);
            hint
        })
    }
}

pub(in crate::terminal) fn resolve_tab_own_hostname(
    state: &WorkbenchState,
    host_id: HostId,
) -> Option<String> {
    match host_id {
        HostId::Local => Some(state.device_prefs.detected_os_name.clone()),
        HostId::Remote(iid) => state
            .runtime
            .remote_host_machine_name(iid)
            .or_else(|| {
                state
                    .hosts
                    .cached_summaries
                    .get(&iid)
                    .and_then(|s| s.host_name.clone())
            })
            .or_else(|| state.hosts.record_for(iid).map(|r| r.display_name.clone())),
    }
}

pub(in crate::terminal) fn format_pending_command_for_shell(
    pending: &PendingTerminalCommand,
    shell_path: Option<&str>,
    is_windows: bool,
) -> String {
    let shell = sage_acp_core::TerminalShellKind::from_shell_path(shell_path, is_windows);
    let resolved = pending.resolved_executable.as_deref().map(Path::new);
    sage_acp_core::format_harness_terminal_command(&pending.command, resolved, shell)
}

/// Rewrites an embedded raw OS hostname inside a shell title (e.g. `user@AKAZA: ~/repo`)
/// to reflect the user's custom Device Name (`user@Akaza Studio: ~/repo`) without altering
/// unrelated words or usernames.
pub fn format_terminal_title_for_device(
    title: &str,
    os_hostname: Option<&str>,
    display_name: &str,
) -> String {
    let display = display_name.trim();
    let Some(os_name) = os_hostname.map(str::trim).filter(|s| !s.is_empty()) else {
        return title.to_owned();
    };
    let os_short = os_name.split('.').next().unwrap_or(os_name);
    if display.is_empty()
        || display.eq_ignore_ascii_case(os_name)
        || display.eq_ignore_ascii_case(os_short)
    {
        return title.to_owned();
    }
    for candidate in [os_name, os_short] {
        if let Some(replaced) = replace_host_token(title, candidate, display) {
            return replaced;
        }
    }
    title.to_owned()
}

fn replace_host_token(title: &str, needle: &str, replacement: &str) -> Option<String> {
    if needle.is_empty() || !needle.is_ascii() {
        return None;
    }
    let lower_title = title.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(rel) = lower_title[offset..].find(&lower_needle) {
        let start = offset + rel;
        let end = start + lower_needle.len();
        let before_ok = title[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| ch == '@' || ch.is_whitespace() || matches!(ch, '[' | '('));
        let after_ok = title[end..]
            .chars()
            .next()
            .is_none_or(|ch| ch.is_whitespace() || matches!(ch, ':' | ']' | ')' | '/' | '-'));
        if before_ok && after_ok {
            let mut out = String::with_capacity(title.len() + replacement.len());
            out.push_str(&title[..start]);
            out.push_str(replacement);
            out.push_str(&title[end..]);
            return Some(out);
        }
        offset = start + 1;
    }
    None
}

/// Detects PowerShell's `Restricted` execution policy `.ps1` block output and returns a concise
/// `.cmd` workaround hint without ever suggesting or altering the user's execution policy (`#1450`).
pub fn detect_powershell_ps1_policy_block(raw: &str) -> Option<String> {
    let plain = strip_ansi_and_collapse(raw);
    let lower = plain.to_ascii_lowercase();
    let pos = lower.find(PS1_POLICY_PHRASE)?;
    let prefix = &plain[..pos];
    let stem = prefix.split_whitespace().rev().find_map(extract_ps1_stem)?;
    Some(format!(
        "PowerShell blocked {stem}.ps1 under your execution policy. Run {stem}.cmd instead."
    ))
}

fn extract_ps1_stem(token: &str) -> Option<String> {
    let clean =
        token.trim_matches(|ch: char| matches!(ch, '\'' | '"' | ',' | ':' | ';' | '(' | ')'));
    let file = clean.rsplit(['/', '\\']).next()?;
    let (stem, ext) = file.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("ps1")
        || stem.is_empty()
        || stem.len() > 64
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(stem.to_owned())
}

fn strip_ansi_and_collapse(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.next() {
                Some('[') => {
                    chars.find(|end| ('@'..='~').contains(end));
                }
                Some(']') => {
                    chars.find(|end| matches!(end, '\x07' | '\\'));
                }
                _ => {}
            }
            continue;
        }
        if matches!(ch, '\r' | '\n') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}
