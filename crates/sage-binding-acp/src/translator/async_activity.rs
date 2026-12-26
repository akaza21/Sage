use sage_acp_core::normalized_label_text;
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::session_event::{
        SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES, SessionActivityState,
    },
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::collaboration::{child_result, child_status};
use super::collaboration_parse::{CollaborationTrack, collaboration_event};
use super::decode::first_text;
use super::events::extract_collaboration_output;
use super::focus::{
    MAX_TRACKED_ASYNC, activity_event, clipped_required, clipped_safe, stated_state,
};
use super::ordered::Ordered;
use super::{AdapterEvent, Fields, StandardAcpTranslator, Translated, TranslationError};

#[derive(Debug, Clone)]
struct AsyncTaskRecord {
    label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    command_line: Option<SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
}

#[derive(Debug, Default)]
pub(super) struct AsyncActivityState {
    tasks: Ordered<AsyncTaskRecord>,
    subagent_aliases: Ordered<String>,
}

impl StandardAcpTranslator {
    pub(super) fn translate_async_update(&mut self, kind: &str, update: &Fields) -> Translated {
        let default = match kind {
            "async_task_state_update" | "subagent_state_update" => SessionActivityState::Completed,
            _ => SessionActivityState::Running,
        };
        let state = stated_state(update, default);
        let events = if kind.starts_with("subagent") {
            self.subagent_update(update, state)?
        } else {
            self.async_task_update(update, state)?
        };
        Ok(events.unwrap_or_else(|| vec![AdapterEvent::Absorbed]))
    }

    fn async_task_update(
        &mut self,
        update: &Fields,
        state: SessionActivityState,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let ids = ["taskId", "task_id", "id", "callId", "toolCallId"];
        let Some(raw_id) = first_text(update, &ids) else {
            return Ok(None);
        };
        let label = first_text(
            update,
            &["label", "title", "description", "summary", "name"],
        );
        let command = first_text(update, &["command", "commandLine", "command_line", "cmd"]);
        let progress = first_text(update, &["progress", "message", "output", "error"]);
        let label_of = |text| clipped_required("activityLabel", text);

        let tasks = &mut self.async_activity.tasks;
        let existing = tasks.get(raw_id);
        let label = label
            .and_then(label_of)
            .or_else(|| existing.map(|task| task.label.clone()))
            .or_else(|| command.and_then(label_of));
        let task = AsyncTaskRecord {
            label: match label {
                Some(label) => label,
                None => RequiredText::new("activityLabel", "Background task")?,
            },
            command_line: command
                .and_then(|command| clipped_safe("commandLine", command))
                .or_else(|| existing.and_then(|task| task.command_line.clone())),
        };
        if state.is_terminal() {
            tasks.retain(|id, _| id != raw_id);
        } else {
            tasks.insert_capped(raw_id, task.clone(), MAX_TRACKED_ASYNC);
        }
        let Some(id) = clipped_required("activityId", &format!("async:{raw_id}")) else {
            return Ok(None);
        };
        let progress = progress.and_then(|text| clipped_required("activityProgress", text));
        let AsyncTaskRecord {
            label,
            command_line,
        } = task;
        let event = activity_event(id, "backgroundTask", label, state, progress, command_line)?;
        Ok(Some(vec![event]))
    }

    fn subagent_track(&self, raw_id: &str) -> Option<String> {
        let aliases = &self.async_activity.subagent_aliases;
        let tracks = &self.turn.collaborations.tracks;
        if let Some(track) = aliases.get(raw_id) {
            return Some(track.clone());
        }
        if tracks.get(raw_id).is_some() {
            return Some(raw_id.to_owned());
        }
        let mut unclaimed = tracks.iter().filter(|(id, track)| {
            track.async_launched && !aliases.iter().any(|(_, mapped)| mapped == id)
        });
        let (first, _) = unclaimed.next()?;
        unclaimed.next().is_none().then(|| first.clone())
    }

    fn subagent_update(
        &mut self,
        update: &Fields,
        state: SessionActivityState,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let ids = [
            "subagentId",
            "subagent_id",
            "conversationId",
            "conversation_id",
            "toolCallId",
            "id",
        ];
        let Some(raw_id) = first_text(update, &ids) else {
            return Ok(None);
        };
        let known = self.subagent_track(raw_id);
        let in_turn = self.terminal.is_none() && self.turn_scope().is_some();
        let track_key = known.as_deref().unwrap_or(raw_id);
        if track_key == self.external_session_id.as_str() {
            tracing::warn!("Ignoring subagent update matching parent session id");
            return Ok(None);
        }
        if !in_turn && known.is_none() {
            return Ok(None);
        }
        self.async_activity.subagent_aliases.insert_capped(
            raw_id,
            track_key.to_owned(),
            MAX_TRACKED_ASYNC,
        );
        let Some(external_id) = clipped_required("externalItemId", track_key) else {
            return Ok(None);
        };
        let names = ["role", "Role", "label", "title", "name", "typeName"];
        let prompt = first_text(update, &["prompt", "Prompt", "message"]);
        let model = first_text(update, &["model", "Model"]);
        let earlier = self.turn.collaborations.tracks.get(track_key).cloned();
        let label = first_text(update, &names)
            .and_then(|name| normalized_label_text("label", name).ok())
            .or_else(|| earlier.as_ref().map(|track| track.label.clone()));
        let (tool_state, turn_state) = match state {
            SessionActivityState::Running => (ToolState::InProgress, TurnState::Running),
            SessionActivityState::Completed => (ToolState::Completed, TurnState::Completed),
            SessionActivityState::Failed => (ToolState::Failed, TurnState::Failed),
            SessionActivityState::Cancelled => (ToolState::Cancelled, TurnState::Cancelled),
        };
        if earlier.is_none()
            && let Some(evicted) = self.turn.collaborations.evict_if_full(MAX_TRACKED_ASYNC)
        {
            let aliases = &mut self.async_activity.subagent_aliases;
            aliases.retain(|_, mapped| *mapped != evicted);
        }
        let (earlier_message, earlier_model) = earlier
            .map(|track| (track.message, track.model))
            .unwrap_or_default();
        let track = CollaborationTrack {
            state: tool_state,
            label: match label {
                Some(label) => label,
                None => SafeText::new("label", "Subagent")?,
            },
            message: prompt
                .and_then(|prompt| normalized_label_text("message", prompt).ok())
                .or(earlier_message),
            model: model
                .and_then(|model| normalized_label_text("model", model).ok())
                .or(earlier_model),
            async_launched: !state.is_terminal(),
        };
        let mut events = Vec::new();
        if in_turn {
            events.push(collaboration_event(&external_id, &track)?);
        }
        if let Some(output) = extract_collaboration_output(update) {
            let lifecycle = if state.is_terminal() {
                ItemLifecycle::Completed
            } else {
                ItemLifecycle::Streaming
            };
            events.extend(child_result(&external_id, lifecycle, &output)?);
        }
        events.push(child_status(&external_id, turn_state)?);
        if let Some(id) = clipped_required("activityId", &format!("subagent:{track_key}"))
            && let Some(label) = clipped_required("activityLabel", track.label.as_str())
        {
            let progress = first_text(update, &["progress", "summary", "error"])
                .and_then(|text| clipped_required("activityProgress", text));
            events.push(activity_event(
                id, "subagent", label, state, progress, None,
            )?);
        }
        self.turn.collaborations.tracks.insert(track_key, track);
        Ok(Some(events))
    }
}
