use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ExternalId,
        session_event::{SESSION_ACTIVITY_LABEL_BYTES, SessionActivityState},
    },
};

use super::async_activity::{
    activity_event, clipped_required, first_str, insert_bounded, parse_activity_state,
};
use super::{AdapterEvent, StandardAcpTranslator, TranslationError};

const FOCUS_ACTIVITY_ID: &str = "acp:focus";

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
        insert_bounded(
            &mut self.async_activity.focus_tools,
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
