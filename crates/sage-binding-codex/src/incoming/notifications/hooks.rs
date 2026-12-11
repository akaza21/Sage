use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ExternalId,
        session_event::{
            SESSION_ACTIVITY_PROGRESS_BYTES, SessionActivity, SessionActivityState,
            SessionScopedEvent,
        },
    },
};
use sage_core::limits::LIMITS;

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{content, identity, text},
};
use super::status_line::status_line;

const HOOK_PATH_BYTES: usize = 32 * 1024;

const EVENT_NAMES: [(&str, &str); 11] = [
    ("preToolUse", "PreToolUse"),
    ("permissionRequest", "PermissionRequest"),
    ("postToolUse", "PostToolUse"),
    ("preCompact", "PreCompact"),
    ("postCompact", "PostCompact"),
    ("sessionStart", "SessionStart"),
    ("sessionEnd", "SessionEnd"),
    ("userPromptSubmit", "UserPromptSubmit"),
    ("subagentStart", "SubagentStart"),
    ("subagentStop", "SubagentStop"),
    ("stop", "Stop"),
];
const SOURCES: [(&str, &str); 11] = [
    ("system", "system"),
    ("user", "user"),
    ("project", "project"),
    ("mdm", "MDM"),
    ("sessionFlags", "session flags"),
    ("plugin", "plugin"),
    ("cloudRequirements", "cloud requirements"),
    ("cloudManagedConfig", "cloud managed config"),
    ("legacyManagedConfigFile", "legacy managed config file"),
    ("legacyManagedConfigMdm", "legacy managed config MDM"),
    ("unknown", "unknown"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HookPhase {
    Started,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunStatus {
    Running,
    Completed,
    Failed,
    Blocked,
    Stopped,
}

pub(super) fn hook_run(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    phase: HookPhase,
) -> Result<IngressDisposition, IngressError> {
    let method = match phase {
        HookPhase::Started => "hook/started",
        HookPhase::Completed => "hook/completed",
    };
    let Ok(thread) = text(params, "threadId", 512) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    adapter.expect_thread(thread).map_err(identity)?;
    let turn = match params.get("turnId") {
        None | Some(Value::Null) => None,
        Some(_) => text(params, "turnId", 512).ok(),
    };
    let Some(run) = params.get("run").and_then(Value::as_object) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(label) = hook_label(run) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(status) = text(run, "status", 32).ok().and_then(run_status) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let state = match (phase, status) {
        (HookPhase::Started, RunStatus::Running) => SessionActivityState::Running,
        (HookPhase::Completed, RunStatus::Completed | RunStatus::Blocked) => {
            SessionActivityState::Completed
        }
        (HookPhase::Completed, RunStatus::Failed) => SessionActivityState::Failed,
        (HookPhase::Completed, RunStatus::Stopped) => SessionActivityState::Cancelled,
        _ => {
            record_unprojected(method);
            return Ok(IngressDisposition::IgnoredLate);
        }
    };
    let Ok(raw_id) = text(run, "id", HOOK_PATH_BYTES) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let progress = progress(run, status)
        .map(|line| RequiredText::new("hookProgress", line))
        .transpose()
        .map_err(content)?;
    let row = SessionActivity {
        id: run_identity(raw_id)?,
        kind: RequiredText::new("activityKind", "hook").map_err(content)?,
        label: RequiredText::new("hookLabel", label).map_err(content)?,
        state,
        progress,
        command_line: None,
        in_previous_turn: turn.is_some_and(|turn| adapter.turn_is_terminal(turn)),
        stoppable: false,
    };
    let in_active_turn = turn
        .is_some_and(|turn| adapter.expect_turn(turn).is_ok() && !adapter.turn_is_terminal(turn));
    match phase {
        HookPhase::Started if in_active_turn => adapter.track_running_hook(&row),
        HookPhase::Started => {}
        HookPhase::Completed => adapter.forget_running_hook(&row),
    }
    Ok(session_event(adapter, thread, row)?.into())
}

pub(super) fn cancelled_hooks(
    adapter: &mut CodexAdapter,
    thread: &str,
) -> Result<Vec<IncomingEvent>, IngressError> {
    adapter
        .cancel_running_hooks()
        .into_iter()
        .map(|row| session_event(adapter, thread, row))
        .collect()
}

fn session_event(
    adapter: &CodexAdapter,
    thread: &str,
    row: SessionActivity,
) -> Result<IncomingEvent, IngressError> {
    Ok(IncomingEvent::Session {
        id: adapter.thread_session_id(thread).map_err(identity)?,
        event: SessionScopedEvent::Activity(row),
    })
}

fn hook_label(run: &Map<String, Value>) -> Option<String> {
    let event = text(run, "eventName", 64).ok()?;
    let event_label = EVENT_NAMES
        .iter()
        .find(|(wire, _)| *wire == event)
        .map_or("Codex", |(_, label)| label);
    let source = text(run, "source", 64).unwrap_or("unknown");
    let source_label = SOURCES
        .iter()
        .find(|(wire, _)| *wire == source)
        .map_or("unknown", |(_, label)| label);
    let order = match run.get("displayOrder") {
        None | Some(Value::Null) => 0,
        Some(value) => value.as_i64().filter(|order| *order >= 0)?,
    };
    Some(format!(
        "{event_label} hook #{} ({source_label})",
        order.saturating_add(1)
    ))
}

fn run_status(value: &str) -> Option<RunStatus> {
    Some(match value {
        "running" => RunStatus::Running,
        "completed" => RunStatus::Completed,
        "failed" => RunStatus::Failed,
        "blocked" => RunStatus::Blocked,
        "stopped" => RunStatus::Stopped,
        _ => return None,
    })
}

fn progress(run: &Map<String, Value>, status: RunStatus) -> Option<String> {
    if status == RunStatus::Running {
        return bounded_wire_text(run.get("statusMessage"))
            .and_then(|message| status_line(message, SESSION_ACTIVITY_PROGRESS_BYTES));
    }
    let prefix = match status {
        RunStatus::Blocked => "Blocked",
        RunStatus::Stopped => "Stopped",
        _ => "",
    };
    let budget = match prefix {
        "" => SESSION_ACTIVITY_PROGRESS_BYTES,
        prefix => SESSION_ACTIVITY_PROGRESS_BYTES - prefix.len() - ": ".len(),
    };
    let output = run
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .find(|entry| entry.get("kind").and_then(Value::as_str) != Some("context"))
        .and_then(|entry| bounded_wire_text(entry.get("text")))
        .and_then(|text| status_line(text, budget));
    match (prefix, output) {
        ("", output) => output,
        (prefix, Some(output)) => Some(format!("{prefix}: {output}")),
        (prefix, None) => Some(prefix.to_owned()),
    }
}

fn run_identity(run_id: &str) -> Result<ExternalId, IngressError> {
    let digest = Sha256::digest(run_id.as_bytes());
    let hex = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    ExternalId::new("hookRunId", format!("hook-{hex}")).map_err(content)
}

fn bounded_wire_text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| text.len() <= LIMITS.wire.frame_bytes as usize && !text.contains('\0'))
}
