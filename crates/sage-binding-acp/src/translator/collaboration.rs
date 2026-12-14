use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value};

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::LIMITS;

pub(super) use super::collaboration_parse::{
    CollaborationTrack, child_key, collaboration_event, has_structural_subagent_shape,
};
use super::collaboration_parse::{output_model_id, parse_collaboration_input};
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
        let had_message = track.message.is_some();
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
        if track.model.is_none()
            && let Some(raw_model) = output_model_id(update)
            && let Ok(model) = normalized_label_text::<256>("model", &raw_model.replace('\0', ""))
        {
            track.model = Some(model);
            changed = true;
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
        if !had_message && let Some(prompt) = &track.message {
            events.push(AdapterEvent::ChildLiveItem {
                child_thread_id: id.clone(),
                child_turn_id: turn_id.clone(),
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
