use std::path::Path;

use serde_json::{Map, Value};

use sage_acp_core::{
    CommandSummaryError, command_with_note, push_pending_change,
    sanitize_permission_command_with_roots, sanitize_permission_cwd,
};
use sage_acp_protocol::contract::SafeText;

use super::super::super::state::{CodexAdapter, command_explore::unwrapped_command};
use super::super::support::sanitize;

const SUMMARY_BYTES: usize = 65_536;

pub(super) fn summary(
    adapter: &CodexAdapter,
    method: &str,
    params: &Map<String, Value>,
    workspace_roots: &[&Path],
) -> SafeText<SUMMARY_BYTES> {
    let shown = match method {
        "item/commandExecution/requestApproval" => command(params, workspace_roots).map(|shown| {
            if adapter.runs_without_sandbox() {
                command_with_note(&shown, "runs without a sandbox")
            } else {
                shown
            }
        }),
        "item/fileChange/requestApproval" => {
            file_change(adapter, params, workspace_roots).ok_or(CommandSummaryError::Undisplayable)
        }
        _ => permissions(params, workspace_roots).ok_or(CommandSummaryError::Undisplayable),
    };
    shown
        .and_then(|text| {
            SafeText::new("permissionSummary", text).map_err(|_| CommandSummaryError::TooLong)
        })
        .unwrap_or_else(placeholder)
}

fn present<'a>(params: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    params.get(key).filter(|value| !value.is_null())
}

fn command(
    params: &Map<String, Value>,
    workspace_roots: &[&Path],
) -> Result<String, CommandSummaryError> {
    let undisplayable = CommandSummaryError::Undisplayable;
    if present(params, "additionalPermissions").is_some()
        || present(params, "kind").is_some_and(|kind| kind != "command")
    {
        return Err(undisplayable);
    }
    let command = present(params, "commandActions")
        .filter(|actions| actions.pointer("/0/type") == Some(&Value::from("unknown")))
        .and_then(unwrapped_command)
        .or_else(|| {
            let raw = present(params, "command")?.as_str()?;
            Some(posix_script(raw).unwrap_or(raw))
        })
        .ok_or(undisplayable)?;
    let shown = sanitize_permission_command_with_roots(command, workspace_roots)?;
    let shown = match present(params, "cwd").and_then(Value::as_str) {
        Some(cwd) => {
            let folder = if workspace_roots.contains(&Path::new(cwd)) {
                ".".to_owned()
            } else {
                sanitize_permission_cwd(cwd, workspace_roots).ok_or(undisplayable)?
            };
            command_with_note(shown.as_str(), &format!("cwd: {folder}"))
        }
        None => shown.as_str().to_owned(),
    };
    let Some(network) = present(params, "networkApprovalContext") else {
        return Ok(shown);
    };
    let plain = |key| {
        let text = network.get(key)?.as_str()?;
        text.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ".-:[]".contains(ch))
            .then_some(text)
    };
    let (protocol, host) = plain("protocol").zip(plain("host")).ok_or(undisplayable)?;
    Ok(command_with_note(
        &shown,
        &format!("network: {protocol} {host}"),
    ))
}

fn posix_script(command: &str) -> Option<&str> {
    let (shell, script) = command.split_once(" -lc ")?;
    let whole = match script.strip_prefix('\'') {
        Some(quoted) => quoted
            .strip_suffix('\'')
            .filter(|text| !text.contains('\''))?,
        None => (!script.contains(['\'', '"', '\\'])).then_some(script)?,
    };
    (!shell.contains(char::is_whitespace)).then_some(whole)
}

fn file_change(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
    workspace_roots: &[&Path],
) -> Option<String> {
    let id = |key| present(params, key)?.as_str();
    let files = adapter.files_awaiting_approval(id("threadId")?, id("itemId")?)?;
    let Some(root) = present(params, "grantRoot") else {
        return Some(files.to_owned());
    };
    let root = sanitize_permission_cwd(root.as_str()?, workspace_roots)?;
    Some(format!("{files}\nWrite anywhere in {root}"))
}

pub(in crate::incoming) fn files(
    item: &Map<String, Value>,
    workspace_roots: &[&Path],
) -> Option<String> {
    let changes = item.get("changes")?.as_array()?;
    if changes.is_empty() {
        return None;
    }
    let shown = |path: &Value| sanitize_permission_cwd(path.as_str()?, workspace_roots);
    let mut text = String::new();
    for change in changes {
        let path = shown(change.get("path")?)?;
        let moved = change.pointer("/kind/move_path").filter(|to| !to.is_null());
        let kind = change.pointer("/kind/type")?.as_str()?;
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&match (moved, kind) {
            (Some(to), _) => format!("Move {path} to {}", shown(to)?),
            (None, "add") => format!("Create {path}"),
            (None, "delete") => format!("Delete {path}"),
            (None, _) => format!("Edit {path}"),
        });
        let diff = change.get("diff").and_then(Value::as_str).unwrap_or("");
        let (old, new) = match kind {
            "add" => (String::new(), diff.to_owned()),
            "delete" => (diff.to_owned(), String::new()),
            _ => (patch_side(diff, '-'), patch_side(diff, '+')),
        };
        push_pending_change(&mut text, &old, &new);
    }
    Some(text)
}

pub(in crate::incoming) fn file_names(files: &str) -> String {
    let names = files
        .lines()
        .filter(|line| !line.starts_with([' ', '-', '+']));
    names.collect::<Vec<_>>().join("\n")
}

fn patch_side(patch: &str, sign: char) -> String {
    let hunks = patch
        .split_inclusive('\n')
        .skip_while(|line| !line.starts_with("@@"));
    hunks
        .filter_map(|line| match line.chars().next()? {
            '@' => Some("…\n"),
            first if first == ' ' || first == sign => Some(&line[1..]),
            '\n' => Some(line),
            _ => None,
        })
        .skip(1)
        .collect()
}

fn permissions(params: &Map<String, Value>, workspace_roots: &[&Path]) -> Option<String> {
    let requested = present(params, "permissions")?;
    let mut lines = Vec::new();
    if requested.pointer("/network/enabled") == Some(&Value::Bool(true)) {
        lines.push("Use the network".to_owned());
    }
    let files = |key| {
        let listed = requested.get("fileSystem").and_then(|files| files.get(key));
        listed.and_then(Value::as_array).into_iter().flatten()
    };
    let shown = |path: &Value| sanitize_permission_cwd(path.as_str()?, workspace_roots);
    for (key, verb) in [("read", "Read"), ("write", "Write")] {
        for path in files(key) {
            lines.push(format!("{verb} {}", shown(path)?));
        }
    }
    for entry in files("entries") {
        let verb = match entry.get("access")?.as_str()? {
            "read" => "Read",
            "write" => "Write",
            "deny" => continue,
            _ => return None,
        };
        let line = format!("{verb} {}", shown(entry.pointer("/path/path")?)?);
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(super) fn tool_call(params: &Map<String, Value>) -> Option<SafeText<SUMMARY_BYTES>> {
    let meta = params.get("_meta")?;
    if meta.get("codex_approval_kind")?.as_str()? != "mcp_tool_call" {
        return None;
    }
    let mut lines = vec![params.get("message")?.as_str()?.to_owned()];
    match meta.get("tool_params").and_then(Value::as_object) {
        Some(values) if !values.is_empty() => lines.extend(
            values
                .iter()
                .map(|(name, value)| format!("{}: {value}", Value::from(name.as_str()))),
        ),
        _ => lines.push("Codex named no values for this tool.".to_owned()),
    }
    let shown = sanitize(&lines.join("\n"));
    Some(
        SafeText::new("permissionSummary", shown)
            .unwrap_or_else(|_| placeholder(CommandSummaryError::TooLong)),
    )
}

fn placeholder(error: CommandSummaryError) -> SafeText<SUMMARY_BYTES> {
    SafeText::new("permissionSummary", error.placeholder()).expect("fixed summary")
}

pub(super) fn reason(params: &Map<String, Value>, from_helper: bool) -> Option<SafeText<2048>> {
    let given = params.get("reason").and_then(Value::as_str).map(str::trim);
    let reason = match given.filter(|given| !given.is_empty()) {
        Some(given) if from_helper => sanitize(&format!("A helper agent asks: {given}")),
        Some(given) => sanitize(given),
        None if from_helper => "A helper agent asks.".to_owned(),
        None => return None,
    };
    let mut end = reason.len().min(2048);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    let reason = reason[..end].trim();
    (!reason.is_empty())
        .then(|| SafeText::new("permissionReason", reason).ok())
        .flatten()
}
