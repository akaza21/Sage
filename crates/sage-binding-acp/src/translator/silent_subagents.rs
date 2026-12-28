//! Subagents whose agent calls them done once they have started and never says when they end.
//!
//! Their steps come in the parent's session, with the subagent's own id before each call id.

use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::RequiredText,
    lifecycle::{ToolState, TurnState},
};

use super::collaboration::{child_key, collaboration_event};
use super::{AdapterEvent, PromptTerminal, StandardAcpTranslator, TranslationError};

const MAX_SETTLED: usize = 48;

pub(super) fn ends_a_step(update: &Map<String, Value>) -> bool {
    let meta = update.get("_meta");
    meta.is_some_and(|meta| meta.pointer("/antigravity/turnUsage").is_some())
}

fn subagent_of(call: &str) -> Option<&str> {
    Some(call.rsplit_once(':')?.0)
}

impl StandardAcpTranslator {
    pub(super) fn copy_steps_to_subagent(
        &mut self,
        events: &mut Vec<AdapterEvent>,
    ) -> Result<(), TranslationError> {
        if !self.profile.silent_subagents {
            return Ok(());
        }
        let mut copies = Vec::new();
        for event in events.iter() {
            let AdapterEvent::Item {
                external_key,
                lifecycle,
                tool_state: tool_state @ Some(_),
                payload,
            } = event
            else {
                continue;
            };
            let subagent = subagent_of(external_key.as_str());
            let Some(track) = subagent.and_then(|id| self.launched_track_of(id)) else {
                continue;
            };
            let child_thread_id = RequiredText::new("externalItemId", track)?;
            copies.push(AdapterEvent::ChildLiveItem {
                child_turn_id: child_key(&child_thread_id, "turn")?,
                child_thread_id,
                item_id: external_key.clone(),
                role: None,
                lifecycle: *lifecycle,
                tool_state: *tool_state,
                payload: payload.clone(),
            });
        }
        events.extend(copies);
        Ok(())
    }

    /// The launch that a subagent's id belongs to, known only while no other launch could be meant.
    fn launched_track_of(&mut self, subagent: &str) -> Option<String> {
        if let Some(track) = self.async_activity.subagent_track(subagent) {
            return Some(track);
        }
        if !self
            .tools
            .iter()
            .any(|(call, _)| subagent_of(call) == Some(subagent))
        {
            return None;
        }
        let track = self.sole_unclaimed_track()?;
        self.async_activity
            .remember_subagent_alias(subagent.to_owned(), track.clone());
        Some(track)
    }

    pub(super) fn settle_silent_subagents(
        &mut self,
        terminal: PromptTerminal,
        events: &mut Vec<AdapterEvent>,
    ) -> Result<(), TranslationError> {
        if !self.profile.silent_subagents {
            return Ok(());
        }
        let is_working = self
            .tools
            .iter()
            .any(|(call, state)| subagent_of(call).is_some() && !state.is_terminal());
        let (state, status) = match terminal {
            PromptTerminal::Completed if !is_working => {
                (ToolState::Completed, TurnState::Completed)
            }
            _ => (ToolState::Cancelled, TurnState::Cancelled),
        };
        let tracks = self.structural.collaborations.tracks.iter_mut();
        let launched = tracks.filter(|(_, track)| track.async_launched);
        for (id, track) in launched.take(MAX_SETTLED) {
            track.async_launched = false;
            track.state = state;
            let id = RequiredText::new("externalItemId", id.as_str())?;
            events.push(collaboration_event(&id, track)?);
            events.push(AdapterEvent::ChildTurnStatus {
                child_turn_id: child_key(&id, "turn")?,
                child_thread_id: id,
                status,
            });
        }
        Ok(())
    }
}
