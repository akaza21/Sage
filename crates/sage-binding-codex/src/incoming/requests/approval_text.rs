use std::{borrow::Cow, path::Path};

use serde_json::{Map, Value};

use sage_acp_core::{
    CommandSummaryError, MessageFields, ResourceMapper, command_with_note, push_pending_change,
    push_pending_patch, sanitize_permission_command_with_roots, sanitize_permission_cwd,
};
use sage_acp_protocol::{access_mode::SessionAccessMode, contract::SafeText};
use sage_core::text::clip_utf8;

use super::super::super::state::{
    CodexAdapter, FilesToApprove,
    command_explore::{script_of, unwrapped_command},
};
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
        .map(Cow::Borrowed)
        .or_else(|| {
            let raw = present(params, "command")?.as_str()?;
            Some(script_of(raw))
        })
        .ok_or(undisplayable)?;
    let shown = sanitize_permission_command_with_roots(&command, workspace_roots)?;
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

fn file_change(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
    workspace_roots: &[&Path],
) -> Option<String> {
    let id = |key| present(params, key)?.as_str();
    let files = adapter.files_awaiting_approval(id("threadId")?, id("itemId")?)?;
    let Some(root) = present(params, "grantRoot") else {
        return Some(files.shown_changes.clone());
    };
    let root = sanitize_permission_cwd(root.as_str()?, workspace_roots)?;
    Some(format!("{}\nWrite anywhere in {root}", files.shown_changes))
}

pub(super) fn accepts_itself(
    adapter: &CodexAdapter,
    method: &str,
    params: &Map<String, Value>,
) -> bool {
    let id = |key| present(params, key)?.as_str();
    adapter.runs_without_sandbox()
        && adapter.turn_access() == SessionAccessMode::AcceptEdits
        && method == "item/fileChange/requestApproval"
        && present(params, "grantRoot").is_none()
        && id("threadId")
            .zip(id("itemId"))
            .and_then(|(thread, item)| adapter.files_awaiting_approval(thread, item))
            .is_some_and(|files| files.stay_in_project)
}

pub(in crate::incoming) fn files<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
) -> Option<FilesToApprove> {
    let changes = item.get("changes")?.as_array()?;
    if changes.is_empty() {
        return None;
    }
    let workspace_roots = mapper.lexical_roots();
    let shown = |path: &Value| sanitize_permission_cwd(path.as_str()?, &workspace_roots);
    let (mut names, mut shown_changes, mut stay_in_project) = (Vec::new(), String::new(), true);
    for change in changes {
        let raw_path = change.get("path")?;
        let path = shown(raw_path)?;
        let moved = change.pointer("/kind/move_path").filter(|to| !to.is_null());
        stay_in_project &= [Some(raw_path), moved]
            .into_iter()
            .flatten()
            .all(|path| path.as_str().is_some_and(|path| mapper.admits_write(path)));
        let kind = change.pointer("/kind/type")?.as_str()?;
        let name = match (moved, kind) {
            (Some(to), _) => format!("Move {path} to {}", shown(to)?),
            (None, "add") => format!("Create {path}"),
            (None, "delete") => format!("Delete {path}"),
            (None, _) => format!("Edit {path}"),
        };
        if !names.is_empty() {
            shown_changes.push('\n');
        }
        shown_changes.push_str(&name);
        names.push(name);
        let diff = change.text("diff").unwrap_or("");
        let raw_path = raw_path.as_str()?;
        match kind {
            "add" => push_pending_change(&mut shown_changes, raw_path, "", diff),
            "delete" => push_pending_change(&mut shown_changes, raw_path, diff, ""),
            _ => push_pending_patch(&mut shown_changes, raw_path, diff),
        }
    }
    Some(FilesToApprove {
        names: names.join(", "),
        shown_changes,
        stay_in_project,
    })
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
    match meta.object("tool_params") {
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
    let given = params.text("reason").map(str::trim);
    let reason = match given.filter(|given| !given.is_empty()) {
        Some(given) if from_helper => sanitize(&format!("A helper agent asks: {given}")),
        Some(given) => sanitize(given),
        None if from_helper => "A helper agent asks.".to_owned(),
        None => return None,
    };
    let reason = clip_utf8(&reason, 2048).trim();
    (!reason.is_empty())
        .then(|| SafeText::new("permissionReason", reason).ok())
        .flatten()
}
