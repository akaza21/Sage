use sage_acp_core::{normalized_label_text, normalized_text};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::collaboration_parse::{
    CollaborationTrack, child_key, collaboration_event, output_model_id, parse_collaboration_input,
};
use super::decode::{lifecycle_for_tool, parse_tool_state, transition_tool};
use super::events::{extract_collaboration_output, is_async_launch_ack, item_key};
use super::ordered::Ordered;
use super::{
    AdapterEvent, Fields, MAX_TRACKED_TOOLS, StandardAcpTranslator, TEXT_BYTES, TranslationError,
};

#[derive(Debug, Default)]
pub(super) struct Collaborations {
    pub(super) tracks: Ordered<CollaborationTrack>,
}

impl Collaborations {
    pub(super) fn evict_if_full(&mut self, cap: usize) -> Option<String> {
        if self.tracks.len() < cap {
            return None;
        }
        let finished = |(_, track): &&(String, CollaborationTrack)| !track.async_launched;
        let mut tracks = self.tracks.iter();
        let oldest = tracks
            .find(finished)
            .or_else(|| self.tracks.iter().next())?;
        let evicted = oldest.0.clone();
        self.tracks.retain(|id, _| id != evicted.as_str());
        Some(evicted)
    }

    pub(super) fn state(&self, id: &str) -> Option<ToolState> {
        self.tracks.get(id).map(|track| track.state)
    }

    pub(super) fn label(&self, id: &str) -> Option<&SafeText<512>> {
        self.tracks.get(id).map(|track| &track.label)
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
        collaboration_event(&item_key(id)?, track).map(Some)
    }
}

pub(super) fn child_status(
    id: &ExternalId,
    status: TurnState,
) -> Result<AdapterEvent, TranslationError> {
    Ok(AdapterEvent::ChildTurnStatus {
        child_thread_id: id.clone(),
        child_turn_id: child_key(id, "turn")?,
        status,
    })
}

fn child_text(
    id: &ExternalId,
    name: &str,
    role: ChildTextRole,
    lifecycle: ItemLifecycle,
    text: SafeText<TEXT_BYTES>,
) -> Result<AdapterEvent, TranslationError> {
    Ok(AdapterEvent::ChildLiveItem {
        child_thread_id: id.clone(),
        child_turn_id: child_key(id, "turn")?,
        item_id: child_key(id, name)?,
        role: Some(role),
        lifecycle,
        tool_state: None,
        payload: NormalizedPayload::Text { text, phase: None },
    })
}

fn child_prompt(
    id: &ExternalId,
    track: &CollaborationTrack,
) -> Result<Option<AdapterEvent>, TranslationError> {
    let Some(prompt) = &track.message else {
        return Ok(None);
    };
    let text = SafeText::new("text", prompt.as_str())?;
    let role = ChildTextRole::User;
    child_text(id, "prompt", role, ItemLifecycle::Completed, text).map(Some)
}

pub(super) fn child_result(
    id: &ExternalId,
    lifecycle: ItemLifecycle,
    output: &str,
) -> Result<Option<AdapterEvent>, TranslationError> {
    let Ok(text) = normalized_text("text", output) else {
        return Ok(None);
    };
    child_text(id, "result", ChildTextRole::Assistant, lifecycle, text).map(Some)
}

fn adopt<T: PartialEq>(known: &mut T, stated: Option<T>) -> bool {
    match stated {
        Some(stated) if stated != *known => {
            *known = stated;
            true
        }
        _ => false,
    }
}

impl StandardAcpTranslator {
    pub(super) fn try_collaboration_call(
        &mut self,
        id: &ExternalId,
        update: &Fields,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let ceiling = &self.profile.capability_ceiling;
        if !ceiling.collaboration_event_projection {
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
        match self.turn.collaborations.state(id.as_str()) {
            Some(known) if known == state => {
                return Ok(Some(vec![AdapterEvent::IgnoredDuplicate]));
            }
            Some(_) => return Err(TranslationError::DuplicateTool),
            None => {}
        }
        if self.turn.collaborations.tracks.len() >= MAX_TRACKED_TOOLS || !self.has_item_room() {
            return Err(TranslationError::ToolLimit);
        }
        let track = CollaborationTrack {
            state,
            label: match parsed.label {
                Some(label) => label,
                None => SafeText::new("label", "Subagent")?,
            },
            message: parsed.message,
            model: parsed.model,
            async_launched: false,
        };
        let mut events = vec![
            collaboration_event(id, &track)?,
            child_status(id, TurnState::Running)?,
        ];
        events.extend(child_prompt(id, &track)?);
        self.turn.collaborations.tracks.insert(id.as_str(), track);
        Ok(Some(events))
    }

    pub(super) fn try_collaboration_update(
        &mut self,
        id: &ExternalId,
        update: &Fields,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let Some(mut track) = self.turn.collaborations.tracks.get(id.as_str()).cloned() else {
            return Ok(None);
        };
        let current = track.state;
        let reported = parse_tool_state(update.get("status"), current)?;
        let next = self.reported_state(id.as_str(), current, reported);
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
            changed |= adopt(&mut track.label, refreshed.label);
            changed |= adopt(&mut track.message, refreshed.message.map(Some));
            changed |= adopt(&mut track.model, refreshed.model.map(Some));
        }
        if track.model.is_none()
            && let Some(model) = output_model_id(update)
            && let Ok(model) = normalized_label_text("model", &model.replace('\0', ""))
        {
            track.model = Some(model);
            changed = true;
        }
        let output = extract_collaboration_output(update);
        let launched = output.as_deref().is_some_and(is_async_launch_ack);
        if next == ToolState::Completed && launched {
            track.async_launched = true;
        } else if !changed && output.is_none() {
            return Ok(Some(vec![AdapterEvent::IgnoredDuplicate]));
        }
        if next != current {
            transition_tool(current, next)?;
            track.state = next;
        }
        let mut events = vec![collaboration_event(id, &track)?];
        if !had_message {
            events.extend(child_prompt(id, &track)?);
        }
        if let Some(output) = output.filter(|_| !launched) {
            events.extend(child_result(id, lifecycle_for_tool(next), &output)?);
        }
        if next.is_terminal() && !track.async_launched {
            let status = match next {
                ToolState::Completed => TurnState::Completed,
                ToolState::Failed => TurnState::Failed,
                _ => TurnState::Cancelled,
            };
            events.push(child_status(id, status)?);
        }
        self.turn.collaborations.tracks.insert(id.as_str(), track);
        Ok(Some(events))
    }
}
