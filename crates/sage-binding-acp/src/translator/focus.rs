use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value};

use sage_acp_core::neutralized;
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{
        ExternalId,
        session_event::{
            SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES,
            SESSION_ACTIVITY_PROGRESS_BYTES, SessionActivity, SessionActivityState,
            SessionScopedEvent,
        },
    },
    lifecycle::{ToolState, TurnState},
};

use super::{AdapterEvent, StandardAcpTranslator, TranslationError};
use crate::surface::SessionUpdateKind;

const FOCUS_ACTIVITY_ID: &str = "acp:focus";
pub(super) const MAX_TRACKED_ASYNC: usize = 64;

impl StandardAcpTranslator {
    pub(super) fn try_focus_call(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let is_focus = update.get("name").and_then(Value::as_str) == Some("update_focus")
            || update
                .get("_meta")
                .and_then(Value::as_object)
                .and_then(|m| m.get("toolName"))
                .and_then(Value::as_str)
                == Some("update_focus");
        let focus = update
            .get("rawInput")
            .and_then(Value::as_object)
            .and_then(|input| first_str(input, &["focus", "summary", "status"]));
        if !is_focus || focus.is_none() {
            return Ok(None);
        }
        let focus = focus.expect("checked");
        insert_fifo(
            &mut self.async_activity.focus_tools,
            &mut self.async_activity.focus_order,
            id.as_str().to_owned(),
            focus.to_owned(),
        );
        Ok(Some(focus_activity_event(
            focus,
            SessionActivityState::Running,
        )?))
    }

    pub(super) fn try_focus_update(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let Some(existing) = self.async_activity.focus_tools.get(id.as_str()).cloned() else {
            return Ok(None);
        };
        let focus = update
            .get("rawInput")
            .and_then(Value::as_object)
            .and_then(|input| first_str(input, &["focus", "summary", "status"]))
            .unwrap_or(&existing);
        let state = parse_activity_state(
            first_str(update, &["status", "state"]),
            SessionActivityState::Completed,
        );
        if state.is_terminal() {
            self.async_activity.focus_tools.remove(id.as_str());
            self.async_activity.focus_order.retain(|k| k != id.as_str());
        }
        Ok(Some(focus_activity_event(focus, state)?))
    }
}

pub(crate) fn focus_activity_event(
    focus: &str,
    state: SessionActivityState,
) -> Result<Vec<AdapterEvent>, TranslationError> {
    let Some(label) = clipped_required::<SESSION_ACTIVITY_LABEL_BYTES>("activityLabel", focus)
    else {
        return Ok(vec![AdapterEvent::Absorbed]);
    };
    Ok(vec![activity_event(
        RequiredText::new("activityId", FOCUS_ACTIVITY_ID)?,
        "focus",
        label,
        state,
        None,
        None,
    )?])
}

fn clipped_clean<const N: usize>(raw: &str) -> Option<String> {
    let clean = neutralized(raw.trim(), true);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(N);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_owned())
}

pub(super) fn clipped_required<const N: usize>(
    field: &'static str,
    raw: &str,
) -> Option<RequiredText<N>> {
    RequiredText::new(field, &clipped_clean::<N>(raw)?).ok()
}

pub(super) fn clipped_safe<const N: usize>(field: &'static str, raw: &str) -> Option<SafeText<N>> {
    SafeText::new(field, &clipped_clean::<N>(raw)?).ok()
}

pub(super) fn parse_activity_state(
    raw: Option<&str>,
    default: SessionActivityState,
) -> SessionActivityState {
    match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("running" | "in_progress" | "inprogress" | "pending" | "started" | "active") => {
            SessionActivityState::Running
        }
        Some("completed" | "complete" | "done" | "succeeded" | "success" | "finished") => {
            SessionActivityState::Completed
        }
        Some("failed" | "fail" | "error" | "errored" | "timed_out" | "timeout") => {
            SessionActivityState::Failed
        }
        Some("cancelled" | "canceled" | "stopped" | "killed" | "aborted" | "interrupted") => {
            SessionActivityState::Cancelled
        }
        _ => default,
    }
}

pub(super) fn states_for_activity(state: SessionActivityState) -> (ToolState, TurnState) {
    match state {
        SessionActivityState::Running => (ToolState::InProgress, TurnState::Running),
        SessionActivityState::Completed => (ToolState::Completed, TurnState::Completed),
        SessionActivityState::Failed => (ToolState::Failed, TurnState::Failed),
        SessionActivityState::Cancelled => (ToolState::Cancelled, TurnState::Cancelled),
    }
}

pub(super) fn insert_fifo<V>(
    map: &mut BTreeMap<String, V>,
    order: &mut VecDeque<String>,
    key: String,
    value: V,
) {
    if !map.contains_key(&key) {
        while map.len() >= MAX_TRACKED_ASYNC {
            if let Some(old) = order.pop_front() {
                map.remove(&old);
            } else {
                break;
            }
        }
        order.push_back(key.clone());
    }
    map.insert(key, value);
}

pub(super) fn first_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        map.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    })
}

pub(super) fn activity_event(
    id: RequiredText<512>,
    kind: &'static str,
    label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    state: SessionActivityState,
    progress: Option<RequiredText<SESSION_ACTIVITY_PROGRESS_BYTES>>,
    command_line: Option<SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
) -> Result<AdapterEvent, TranslationError> {
    Ok(AdapterEvent::Session(SessionScopedEvent::Activity(
        SessionActivity {
            id,
            kind: RequiredText::new("activityKind", kind)?,
            label,
            state,
            progress,
            command_line,
            in_previous_turn: false,
            stoppable: false,
        },
    )))
}

pub(super) fn is_async_update(frame: &Value) -> bool {
    frame.get("method").and_then(Value::as_str) == Some("session/update")
        && matches!(
            frame
                .pointer("/params/update/sessionUpdate")
                .and_then(Value::as_str)
                .and_then(SessionUpdateKind::parse),
            Some(
                SessionUpdateKind::AsyncTaskSpawned
                    | SessionUpdateKind::AsyncTaskProgress
                    | SessionUpdateKind::AsyncTaskStateUpdate
                    | SessionUpdateKind::SubagentSpawned
                    | SessionUpdateKind::SubagentStateUpdate
            )
        )
}
