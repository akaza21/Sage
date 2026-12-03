use std::collections::BTreeMap;

use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::ToolState,
};
use sage_core::limits::LIMITS;

use super::super::sanitize::normalized_label_text;
use super::decode::{lifecycle_for_tool, parse_tool_state, transition_tool};
use super::{AdapterEvent, MAX_TRACKED_TOOLS, StandardAcpTranslator, TranslationError};
use sage_acp_protocol::contract::RequiredText;

#[derive(Debug, Default)]
pub(super) struct CollaborationState {
    tracks: BTreeMap<String, CollaborationTrack>,
}

impl CollaborationState {
    pub(super) fn count(&self) -> usize {
        self.tracks.len()
    }

    pub(super) fn clear(&mut self) {
        self.tracks.clear();
    }

    pub(super) fn state(&self, id: &str) -> Option<ToolState> {
        self.tracks.get(id).map(|track| track.state)
    }

    pub(super) fn label(&self, id: &str) -> Option<&SafeText<512>> {
        self.tracks.get(id).map(|track| &track.label)
    }

    pub(super) fn set_waiting(&mut self, id: &str) -> bool {
        let Some(track) = self.tracks.get_mut(id) else {
            return false;
        };
        track.state = ToolState::WaitingForApproval;
        true
    }

    pub(super) fn settle_permission(
        &mut self,
        id: &str,
        next: ToolState,
    ) -> Result<Option<AdapterEvent>, TranslationError> {
        let Some(track) = self.tracks.get_mut(id) else {
            return Ok(None);
        };
        if track.state.is_terminal() {
            return Ok(Some(AdapterEvent::IgnoredDuplicate));
        }
        transition_tool(track.state, next)?;
        track.state = next;
        let external_key: ExternalId = RequiredText::new("externalItemId", id)?;
        Ok(Some(collaboration_event(&external_key, track)?))
    }
}

#[derive(Debug, Clone)]
struct CollaborationTrack {
    state: ToolState,
    label: SafeText<512>,
    message: Option<SafeText<16384>>,
    model: Option<SafeText<256>>,
}

struct CollaborationInput {
    label: Option<SafeText<512>>,
    message: Option<SafeText<16384>>,
    model: Option<SafeText<256>>,
}

pub(super) fn has_structural_subagent_shape(update: &Map<String, Value>) -> bool {
    if update
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| matches!(name, "invoke_subagent" | "Task" | "Agent"))
    {
        return true;
    }
    let Some(input) = update.get("rawInput").and_then(Value::as_object) else {
        return false;
    };
    let has_prompt = input
        .get("Prompt")
        .or_else(|| input.get("prompt"))
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    let has_role = input
        .get("Role")
        .or_else(|| input.get("role"))
        .or_else(|| input.get("TypeName"))
        .or_else(|| input.get("subagent_type"))
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    has_prompt && has_role
}

impl StandardAcpTranslator {
    pub(super) fn try_collaboration_call(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        if !self
            .profile
            .capability_ceiling
            .collaboration_event_projection
        {
            return Ok(None);
        }
        let Some(parsed) = parse_collaboration_input(update)? else {
            return Ok(None);
        };
        let state = parse_tool_state(update.get("status"), ToolState::Pending)?;
        if let Some(existing) = self.structural.collaborations.tracks.get(id.as_str()) {
            return if existing.state == state {
                Ok(Some(vec![AdapterEvent::IgnoredDuplicate]))
            } else {
                Err(TranslationError::DuplicateTool)
            };
        }
        if self.structural.collaborations.tracks.len() >= MAX_TRACKED_TOOLS
            || self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(TranslationError::ToolLimit);
        }
        let label = match parsed.label {
            Some(label) => label,
            None => SafeText::new("label", "Subagent")?,
        };
        let track = CollaborationTrack {
            state,
            label,
            message: parsed.message,
            model: parsed.model,
        };
        let event = collaboration_event(id, &track)?;
        self.structural
            .collaborations
            .tracks
            .insert(id.as_str().to_owned(), track);
        Ok(Some(vec![event]))
    }

    pub(super) fn try_collaboration_update(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let Some(mut track) = self
            .structural
            .collaborations
            .tracks
            .get(id.as_str())
            .cloned()
        else {
            return Ok(None);
        };
        let current = track.state;
        let parsed_state = parse_tool_state(update.get("status"), current)?;
        let next = if matches!(
            current,
            ToolState::InProgress | ToolState::WaitingForApproval
        ) && parsed_state == ToolState::Pending
        {
            ToolState::WaitingForApproval
        } else {
            parsed_state
        };
        if current.is_terminal() {
            return Ok(Some(vec![if next != current {
                AdapterEvent::IgnoredLate
            } else {
                AdapterEvent::IgnoredDuplicate
            }]));
        }
        let mut changed = next != current;
        if let Some(refreshed) = parse_collaboration_input(update)? {
            if let Some(label) = refreshed.label
                && label != track.label
            {
                track.label = label;
                changed = true;
            }
            if let Some(message) = refreshed.message
                && track.message.as_ref() != Some(&message)
            {
                track.message = Some(message);
                changed = true;
            }
            if let Some(model) = refreshed.model
                && track.model.as_ref() != Some(&model)
            {
                track.model = Some(model);
                changed = true;
            }
        }
        if !changed {
            return Ok(Some(vec![AdapterEvent::IgnoredDuplicate]));
        }
        if next != current {
            transition_tool(current, next)?;
            track.state = next;
        }
        let event = collaboration_event(id, &track)?;
        self.structural
            .collaborations
            .tracks
            .insert(id.as_str().to_owned(), track);
        Ok(Some(vec![event]))
    }
}

fn parse_collaboration_input(
    update: &Map<String, Value>,
) -> Result<Option<CollaborationInput>, TranslationError> {
    if !matches!(
        update.get("kind").and_then(Value::as_str),
        None | Some("other") | Some("subagent")
    ) || !has_structural_subagent_shape(update)
    {
        return Ok(None);
    }
    let input = update.get("rawInput").and_then(Value::as_object);
    let raw_label = input
        .and_then(|map| {
            map.get("Role")
                .or_else(|| map.get("role"))
                .or_else(|| map.get("TypeName"))
                .or_else(|| map.get("subagent_type"))
                .or_else(|| map.get("description"))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| {
                    !title.is_empty()
                        && !matches!(
                            *title,
                            "Run invoke_subagent" | "Run Task" | "Run Agent" | "invoke_subagent"
                        )
                })
        });
    let raw_prompt = input
        .and_then(|map| map.get("Prompt").or_else(|| map.get("prompt")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let raw_model = input
        .and_then(|map| map.get("Model").or_else(|| map.get("model")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    Ok(Some(CollaborationInput {
        label: raw_label
            .map(|text| normalized_label_text::<512>("label", &text.replace('\0', "")))
            .transpose()?,
        message: raw_prompt
            .map(|text| normalized_label_text::<16384>("message", &text.replace('\0', "")))
            .transpose()?,
        model: raw_model
            .map(|text| normalized_label_text::<256>("model", &text.replace('\0', "")))
            .transpose()?,
    }))
}

fn collaboration_event(
    id: &ExternalId,
    track: &CollaborationTrack,
) -> Result<AdapterEvent, TranslationError> {
    let agent_state = match track.state {
        ToolState::Pending | ToolState::InProgress | ToolState::WaitingForApproval => "running",
        ToolState::Completed => "completed",
        ToolState::Failed => "errored",
        ToolState::Cancelled | ToolState::Declined => "interrupted",
    };
    let agent = SafeText::new("agentKey", id.as_str())?;
    Ok(AdapterEvent::Item {
        external_key: id.clone(),
        lifecycle: lifecycle_for_tool(track.state),
        tool_state: None,
        payload: NormalizedPayload::Collaboration {
            label: SafeText::new("label", "Subagent")?,
            message: track.message.clone(),
            receiver_labels: BoundedVec::new("receiverLabels", vec![track.label.clone()])?,
            operation: Some(SafeText::new("operation", "spawnAgent")?),
            agent_key: None,
            agent_keys: BoundedVec::new("agentKeys", vec![agent.clone()])?,
            agent_states: BoundedVec::new(
                "agentStates",
                vec![(agent, SafeText::new("agentState", agent_state)?)],
            )?,
            model: track.model.clone(),
            reasoning_effort: None,
        },
    })
}
