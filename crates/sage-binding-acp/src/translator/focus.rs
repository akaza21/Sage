use serde_json::Value;

use sage_acp_core::{MessageFields, neutralized};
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
};
use sage_core::text::clip_utf8;

use super::decode::{filled, first_text};
use super::{AdapterEvent, Fields, StandardAcpTranslator, Translated, TranslationError};

const FOCUS_ACTIVITY_ID: &str = "acp:focus";
pub(super) const MAX_TRACKED_ASYNC: usize = 64;

fn stated_focus(update: &Fields) -> Option<&str> {
    let input = update.object("rawInput")?;
    first_text(input, &["focus", "summary", "status"])
}

impl StandardAcpTranslator {
    pub(super) fn try_focus_call(
        &mut self,
        id: &ExternalId,
        update: &Fields,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let meta = update.object("_meta");
        let is_focus = update.text("name") == Some("update_focus")
            || meta.and_then(|meta| meta.text("toolName")) == Some("update_focus");
        let Some(focus) = stated_focus(update).filter(|_| is_focus) else {
            return Ok(None);
        };
        let tools = &mut self.turn.focus_tools;
        tools.insert_capped(id.as_str(), focus.to_owned(), MAX_TRACKED_ASYNC);
        focus_activity_event(focus, SessionActivityState::Running).map(Some)
    }

    pub(super) fn try_focus_update(
        &mut self,
        id: &ExternalId,
        update: &Fields,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let tools = &mut self.turn.focus_tools;
        let Some(existing) = tools.get(id.as_str()) else {
            return Ok(None);
        };
        let state = stated_state(update, SessionActivityState::Completed);
        let events = focus_activity_event(stated_focus(update).unwrap_or(existing), state)?;
        if state.is_terminal() {
            tools.retain(|tool, _| tool != id.as_str());
        }
        Ok(Some(events))
    }
}

pub(crate) fn focus_activity_event(focus: &str, state: SessionActivityState) -> Translated {
    let Some(label) = clipped_required("activityLabel", focus) else {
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
    Some(clip_utf8(filled(&clean)?, N).to_owned())
}

pub(super) fn clipped_required<const N: usize>(
    field: &'static str,
    raw: &str,
) -> Option<RequiredText<N>> {
    RequiredText::new(field, clipped_clean::<N>(raw)?).ok()
}

pub(super) fn clipped_safe<const N: usize>(field: &'static str, raw: &str) -> Option<SafeText<N>> {
    SafeText::new(field, clipped_clean::<N>(raw)?).ok()
}

pub(super) fn stated_state(update: &Fields, default: SessionActivityState) -> SessionActivityState {
    let stated = first_text(update, &["state", "status"]);
    match stated.map(str::to_ascii_lowercase).as_deref() {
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

pub(super) fn is_async_kind(kind: &str) -> bool {
    matches!(
        kind,
        "async_task_spawned"
            | "async_task_progress"
            | "async_task_state_update"
            | "subagent_spawned"
            | "subagent_state_update"
    )
}

pub(super) fn is_async_update(frame: &Value) -> bool {
    let kind = frame.pointer("/params/update/sessionUpdate");
    frame.text("method") == Some("session/update")
        && kind.and_then(Value::as_str).is_some_and(is_async_kind)
}
