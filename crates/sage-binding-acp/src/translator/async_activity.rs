use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value};

use sage_acp_core::{normalized_label_text, normalized_text};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{RequiredText, SafeText},
    intent::{
        NormalizedPayload,
        session_event::{
            SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES,
            SESSION_ACTIVITY_PROGRESS_BYTES, SessionActivityState,
        },
    },
    lifecycle::ItemLifecycle,
};

use super::collaboration::{CollaborationTrack, child_key, collaboration_event};
use super::events::extract_collaboration_output;
use super::focus::{
    MAX_TRACKED_ASYNC, activity_event, clipped_required, clipped_safe, first_str, insert_fifo,
    parse_activity_state, states_for_activity,
};
use super::{AdapterEvent, StandardAcpTranslator, TranslationError};
use crate::surface::SessionUpdateKind;

#[derive(Debug, Clone)]
struct AsyncTaskRecord {
    label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    command_line: Option<SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
}

#[derive(Debug, Default)]
pub(super) struct AsyncActivityState {
    tasks: BTreeMap<String, AsyncTaskRecord>,
    task_order: VecDeque<String>,
    pub(super) focus_tools: BTreeMap<String, String>,
    pub(super) focus_order: VecDeque<String>,
    subagent_aliases: BTreeMap<String, String>,
    alias_order: VecDeque<String>,
}

impl AsyncActivityState {
    pub(super) fn clear_turn(&mut self) {
        self.focus_tools.clear();
        self.focus_order.clear();
    }

    pub(super) fn remember_subagent_alias(&mut self, alias: String, track_id: String) {
        insert_fifo(
            &mut self.subagent_aliases,
            &mut self.alias_order,
            alias,
            track_id,
        );
    }
}

impl StandardAcpTranslator {
    pub(super) fn translate_async_update(
        &mut self,
        kind: SessionUpdateKind,
        update: &Map<String, Value>,
    ) -> Result<Vec<AdapterEvent>, TranslationError> {
        match kind {
            SessionUpdateKind::AsyncTaskSpawned | SessionUpdateKind::AsyncTaskProgress => {
                self.translate_async_task_update(update, SessionActivityState::Running)
            }
            SessionUpdateKind::AsyncTaskStateUpdate => {
                self.translate_async_task_update(update, SessionActivityState::Completed)
            }
            SessionUpdateKind::SubagentSpawned => {
                self.translate_subagent_update(update, SessionActivityState::Running)
            }
            SessionUpdateKind::SubagentStateUpdate => {
                self.translate_subagent_update(update, SessionActivityState::Completed)
            }
            _ => Ok(vec![AdapterEvent::Absorbed]),
        }
    }

    pub(super) fn translate_async_task_update(
        &mut self,
        update: &Map<String, Value>,
        default_state: SessionActivityState,
    ) -> Result<Vec<AdapterEvent>, TranslationError> {
        let Some(raw_id) = first_str(update, &["taskId", "task_id", "id", "callId", "toolCallId"])
        else {
            return Ok(vec![AdapterEvent::Absorbed]);
        };
        let state = parse_activity_state(first_str(update, &["state", "status"]), default_state);
        let raw_label = first_str(
            update,
            &["label", "title", "description", "summary", "name"],
        );
        let raw_command = first_str(update, &["command", "commandLine", "command_line", "cmd"]);
        let raw_progress = first_str(update, &["progress", "message", "output", "error"]);

        let existing = self.async_activity.tasks.get(raw_id).cloned();
        let label = raw_label
            .and_then(|s| clipped_required::<SESSION_ACTIVITY_LABEL_BYTES>("activityLabel", s))
            .or_else(|| existing.as_ref().map(|r| r.label.clone()))
            .or_else(|| {
                raw_command.and_then(|s| {
                    clipped_required::<SESSION_ACTIVITY_LABEL_BYTES>("activityLabel", s)
                })
            })
            .unwrap_or_else(|| {
                RequiredText::new("activityLabel", "Background task").expect("valid")
            });
        let command_line = raw_command
            .and_then(|s| clipped_safe::<SESSION_ACTIVITY_COMMAND_LINE_BYTES>("commandLine", s))
            .or_else(|| existing.and_then(|r| r.command_line));
        let progress = raw_progress.and_then(|s| {
            clipped_required::<SESSION_ACTIVITY_PROGRESS_BYTES>("activityProgress", s)
        });

        if state.is_terminal() {
            self.async_activity.tasks.remove(raw_id);
            self.async_activity.task_order.retain(|k| k != raw_id);
        } else {
            insert_fifo(
                &mut self.async_activity.tasks,
                &mut self.async_activity.task_order,
                raw_id.to_owned(),
                AsyncTaskRecord {
                    label: label.clone(),
                    command_line: command_line.clone(),
                },
            );
        }

        let Some(activity_id) = clipped_required::<512>("activityId", &format!("async:{raw_id}"))
        else {
            return Ok(vec![AdapterEvent::Absorbed]);
        };
        Ok(vec![activity_event(
            activity_id,
            "backgroundTask",
            label,
            state,
            progress,
            command_line,
        )?])
    }

    pub(super) fn translate_subagent_update(
        &mut self,
        update: &Map<String, Value>,
        default_state: SessionActivityState,
    ) -> Result<Vec<AdapterEvent>, TranslationError> {
        let Some(raw_id) = first_str(
            update,
            &[
                "subagentId",
                "subagent_id",
                "conversationId",
                "conversation_id",
                "toolCallId",
                "id",
            ],
        ) else {
            return Ok(vec![AdapterEvent::Absorbed]);
        };
        let state = parse_activity_state(first_str(update, &["state", "status"]), default_state);
        let raw_label = first_str(
            update,
            &["role", "Role", "label", "title", "name", "typeName"],
        );
        let raw_prompt = first_str(update, &["prompt", "Prompt", "message"]);
        let raw_model = first_str(update, &["model", "Model"]);
        let raw_progress = first_str(update, &["progress", "summary", "error"]);

        let track_key = self
            .async_activity
            .subagent_aliases
            .get(raw_id)
            .cloned()
            .or_else(|| {
                self.structural
                    .collaborations
                    .tracks
                    .contains_key(raw_id)
                    .then(|| raw_id.to_owned())
            })
            .or_else(|| {
                let mut unclaimed = self
                    .structural
                    .collaborations
                    .tracks
                    .iter()
                    .filter(|(id, track)| {
                        track.async_launched
                            && !self
                                .async_activity
                                .subagent_aliases
                                .values()
                                .any(|mapped| mapped == *id)
                    })
                    .map(|(id, _)| id.clone());
                let first = unclaimed.next()?;
                unclaimed.next().is_none().then_some(first)
            })
            .unwrap_or_else(|| raw_id.to_owned());
        if track_key == self.external_session_id.as_str() {
            tracing::warn!("Ignoring subagent update matching parent session id");
            return Ok(vec![AdapterEvent::Absorbed]);
        }
        let resolved_existing = track_key != raw_id
            || self.async_activity.subagent_aliases.contains_key(raw_id)
            || self
                .structural
                .collaborations
                .tracks
                .contains_key(&track_key);
        if (self.terminal.is_some() || self.turn_scope().is_none()) && !resolved_existing {
            return Ok(vec![AdapterEvent::Absorbed]);
        }
        self.async_activity
            .remember_subagent_alias(raw_id.to_owned(), track_key.clone());

        let Some(external_id) = clipped_required::<512>("externalItemId", &track_key) else {
            return Ok(vec![AdapterEvent::Absorbed]);
        };
        let label = raw_label
            .and_then(|s| normalized_label_text::<512>("label", s).ok())
            .or_else(|| self.structural.collaborations.label(&track_key).cloned())
            .unwrap_or_else(|| SafeText::new("label", "Subagent").expect("valid"));
        let (next_tool_state, next_turn_state) = states_for_activity(state);
        let message = raw_prompt.and_then(|s| normalized_label_text::<16384>("message", s).ok());
        let model = raw_model.and_then(|s| normalized_label_text::<256>("model", s).ok());
        let (track, evicted) = self.structural.collaborations.upsert_async_track(
            track_key.clone(),
            MAX_TRACKED_ASYNC,
            || CollaborationTrack {
                state: next_tool_state,
                label: label.clone(),
                message: message.clone(),
                model: model.clone(),
                async_launched: !state.is_terminal(),
            },
        );
        track.state = next_tool_state;
        track.label = label.clone();
        if let Some(m) = message {
            track.message = Some(m);
        }
        if let Some(m) = model {
            track.model = Some(m);
        }
        track.async_launched = !state.is_terminal();
        let track = track.clone();
        if let Some(evicted) = evicted {
            self.async_activity
                .subagent_aliases
                .retain(|_, mapped| mapped != &evicted);
            self.async_activity
                .alias_order
                .retain(|k| self.async_activity.subagent_aliases.contains_key(k));
        }

        let mut events = Vec::new();
        if self.turn_scope().is_some() && self.terminal.is_none() {
            events.push(collaboration_event(&external_id, &track)?);
        }
        let turn_id = child_key(&external_id, "turn")?;
        if let Some(output) = extract_collaboration_output(update)
            && let Ok(text) = normalized_text::<262_144>("text", &output)
        {
            events.push(AdapterEvent::ChildLiveItem {
                child_thread_id: external_id.clone(),
                child_turn_id: turn_id.clone(),
                item_id: child_key(&external_id, "result")?,
                role: Some(ChildTextRole::Assistant),
                lifecycle: if state.is_terminal() {
                    ItemLifecycle::Completed
                } else {
                    ItemLifecycle::Streaming
                },
                tool_state: None,
                payload: NormalizedPayload::Text { text, phase: None },
            });
        }
        events.push(AdapterEvent::ChildTurnStatus {
            child_thread_id: external_id.clone(),
            child_turn_id: turn_id,
            status: next_turn_state,
        });
        if let Some(activity_id) =
            clipped_required::<512>("activityId", &format!("subagent:{track_key}"))
            && let Some(act_label) =
                clipped_required::<SESSION_ACTIVITY_LABEL_BYTES>("activityLabel", label.as_str())
        {
            let progress = raw_progress.and_then(|s| {
                clipped_required::<SESSION_ACTIVITY_PROGRESS_BYTES>("activityProgress", s)
            });
            events.push(activity_event(
                activity_id,
                "subagent",
                act_label,
                state,
                progress,
                None,
            )?);
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::super::collaboration::{CollaborationState, CollaborationTrack};
    use sage_acp_protocol::{contract::SafeText, lifecycle::ToolState};

    fn dummy_track(async_launched: bool) -> CollaborationTrack {
        CollaborationTrack {
            state: if async_launched {
                ToolState::InProgress
            } else {
                ToolState::Completed
            },
            label: SafeText::new("label", "Sub").unwrap(),
            message: None,
            model: None,
            async_launched,
        }
    }

    #[test]
    fn collaboration_tracks_evict_oldest_finished_fifo_and_reset_between_turns() {
        let mut collab = CollaborationState::default();
        // Turn 1: 63 finished structural tracks ("z-00".."z-62") + 1 running async track ("a-live").
        for i in 0..63 {
            collab.insert_track(format!("z-{i:02}"), dummy_track(false));
        }
        let (_, ev) = collab.upsert_async_track("a-live".into(), 64, || dummy_track(true));
        assert!(ev.is_none());
        // Inserting #65 evicts the oldest finished track ("z-00"), NOT running "a-live".
        let (_, ev) = collab.upsert_async_track("b-next".into(), 64, || dummy_track(true));
        assert_eq!(ev.as_deref(), Some("z-00"));
        assert!(collab.tracks.contains_key("a-live"));
        assert_eq!(collab.count(), 64);

        // Turn 2: clear resets both tracks and order so cap holds cleanly without stale keys.
        collab.clear();
        assert_eq!(collab.count(), 0);
        for i in 0..64 {
            collab.insert_track(format!("t2-{i:02}"), dummy_track(false));
        }
        let (_, ev) = collab.upsert_async_track("t2-64".into(), 64, || dummy_track(true));
        assert_eq!(ev.as_deref(), Some("t2-00"));
        assert_eq!(collab.count(), 64);
    }
}
