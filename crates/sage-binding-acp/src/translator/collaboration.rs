use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value};

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::LIMITS;

use super::decode::{lifecycle_for_tool, parse_tool_state, transition_tool};
use super::events::{extract_collaboration_output, is_async_launch_ack};
use super::{AdapterEvent, MAX_TRACKED_TOOLS, StandardAcpTranslator, TranslationError};
use sage_acp_core::{normalized_label_text, normalized_text};
use sage_acp_protocol::contract::RequiredText;

#[derive(Debug, Default)]
pub(super) struct CollaborationState {
    pub(super) tracks: BTreeMap<String, CollaborationTrack>,
    order: VecDeque<String>,
}

impl CollaborationState {
    pub(super) fn count(&self) -> usize {
        self.tracks.len()
    }

    pub(super) fn clear(&mut self) {
        self.tracks.clear();
        self.order.clear();
    }

    pub(super) fn insert_track(&mut self, id: String, track: CollaborationTrack) {
        if !self.tracks.contains_key(&id) {
            self.order.push_back(id.clone());
        }
        self.tracks.insert(id, track);
    }

    pub(super) fn evict_if_full(&mut self, cap: usize) -> Option<String> {
        if self.tracks.len() < cap {
            return None;
        }
        let evicted = self
            .order
            .iter()
            .find(|k| self.tracks.get(*k).is_some_and(|t| !t.async_launched))
            .cloned()
            .or_else(|| {
                self.order
                    .iter()
                    .find(|k| self.tracks.contains_key(*k))
                    .cloned()
            })
            .or_else(|| self.tracks.keys().next().cloned())?;
        self.tracks.remove(&evicted);
        self.order.retain(|k| k != &evicted);
        Some(evicted)
    }

    pub(super) fn upsert_async_track(
        &mut self,
        id: String,
        cap: usize,
        create: impl FnOnce() -> CollaborationTrack,
    ) -> (&mut CollaborationTrack, Option<String>) {
        let evicted = if self.tracks.contains_key(&id) {
            None
        } else {
            let ev = self.evict_if_full(cap);
            self.order.push_back(id.clone());
            ev
        };
        let entry = self.tracks.entry(id).or_insert_with(create);
        (entry, evicted)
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
pub(super) struct CollaborationTrack {
    pub(super) state: ToolState,
    pub(super) label: SafeText<512>,
    pub(super) message: Option<SafeText<16384>>,
    pub(super) model: Option<SafeText<256>>,
    pub(super) async_launched: bool,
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
        if id == &self.external_session_id {
            tracing::warn!("Ignoring collaboration tool call matching parent session id");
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
            async_launched: false,
        };
        let mut events = vec![collaboration_event(id, &track)?];
        let turn_id = child_key(id, "turn")?;
        events.push(AdapterEvent::ChildTurnStatus {
            child_thread_id: id.clone(),
            child_turn_id: turn_id.clone(),
            status: TurnState::Running,
        });
        if let Some(prompt) = &track.message {
            events.push(AdapterEvent::ChildLiveItem {
                child_thread_id: id.clone(),
                child_turn_id: turn_id,
                item_id: child_key(id, "prompt")?,
                role: Some(ChildTextRole::User),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: NormalizedPayload::Text {
                    text: SafeText::new("text", prompt.as_str())?,
                    phase: None,
                },
            });
        }
        self.structural
            .collaborations
            .insert_track(id.as_str().to_owned(), track);
        Ok(Some(events))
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
        let output = extract_collaboration_output(update);
        if next == ToolState::Completed && output.as_deref().is_some_and(is_async_launch_ack) {
            track.async_launched = true;
            changed = true;
        }
        if !changed && output.is_none() {
            return Ok(Some(vec![AdapterEvent::IgnoredDuplicate]));
        }
        if next != current {
            transition_tool(current, next)?;
            track.state = next;
        }
        let mut events = vec![collaboration_event(id, &track)?];
        let turn_id = child_key(id, "turn")?;
        if let Some(raw_output) = output
            && !is_async_launch_ack(&raw_output)
            && let Ok(text) = normalized_text::<262_144>("text", &raw_output)
        {
            events.push(AdapterEvent::ChildLiveItem {
                child_thread_id: id.clone(),
                child_turn_id: turn_id.clone(),
                item_id: child_key(id, "result")?,
                role: Some(ChildTextRole::Assistant),
                lifecycle: lifecycle_for_tool(track.state),
                tool_state: None,
                payload: NormalizedPayload::Text { text, phase: None },
            });
        }
        if track.state.is_terminal() && !track.async_launched {
            events.push(AdapterEvent::ChildTurnStatus {
                child_thread_id: id.clone(),
                child_turn_id: turn_id,
                status: match track.state {
                    ToolState::Completed => TurnState::Completed,
                    ToolState::Failed => TurnState::Failed,
                    _ => TurnState::Cancelled,
                },
            });
        }
        self.structural
            .collaborations
            .insert_track(id.as_str().to_owned(), track);
        Ok(Some(events))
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
    let pick = |keys: &[&str]| -> Option<&str> {
        let map = input?;
        keys.iter()
            .find_map(|k| map.get(*k))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    let raw_label =
        pick(&["Role", "role", "TypeName", "subagent_type", "description"]).or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| {
                    !t.is_empty()
                        && !matches!(
                            *t,
                            "Run invoke_subagent" | "Run Task" | "Run Agent" | "invoke_subagent"
                        )
                })
        });
    let raw_prompt = pick(&["Prompt", "prompt"]);
    let raw_model = pick(&["Model", "model"]);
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

pub(super) fn child_key(id: &ExternalId, suffix: &str) -> Result<ExternalId, TranslationError> {
    let base = id.as_str();
    let max_base = 512 - suffix.len() - 1;
    let prefix = &base[..base.len().min(max_base)];
    Ok(RequiredText::new(
        "externalItemId",
        format!("{prefix}:{suffix}"),
    )?)
}

pub(super) fn collaboration_event(
    id: &ExternalId,
    track: &CollaborationTrack,
) -> Result<AdapterEvent, TranslationError> {
    let agent_state = if track.async_launched {
        "running"
    } else {
        match track.state {
            ToolState::Pending | ToolState::InProgress | ToolState::WaitingForApproval => "running",
            ToolState::Completed => "completed",
            ToolState::Failed => "errored",
            ToolState::Cancelled | ToolState::Declined => "interrupted",
        }
    };
    let agent = SafeText::new("agentKey", id.as_str())?;
    Ok(AdapterEvent::ChildThreadItem {
        external_key: id.clone(),
        lifecycle: if track.async_launched {
            ItemLifecycle::Streaming
        } else {
            lifecycle_for_tool(track.state)
        },
        child_thread_id: id.clone(),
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
