use std::collections::BTreeMap;

use serde_json::{Map, Value};

use sage_acp_core::{neutralized, normalized_label_text, normalized_text};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{RequiredText, SafeText},
    intent::{
        NormalizedPayload,
        session_event::{
            SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES,
            SESSION_ACTIVITY_PROGRESS_BYTES, SessionActivity, SessionActivityState,
            SessionScopedEvent,
        },
    },
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::collaboration::{CollaborationTrack, child_key, collaboration_event};
use super::events::extract_collaboration_output;
use super::{AdapterEvent, StandardAcpTranslator, TranslationError};
use crate::surface::SessionUpdateKind;

const MAX_TRACKED_ASYNC: usize = 64;

#[derive(Debug, Clone)]
struct AsyncTaskRecord {
    label: RequiredText<SESSION_ACTIVITY_LABEL_BYTES>,
    command_line: Option<SafeText<SESSION_ACTIVITY_COMMAND_LINE_BYTES>>,
}

#[derive(Debug, Default)]
pub(super) struct AsyncActivityState {
    tasks: BTreeMap<String, AsyncTaskRecord>,
    pub(super) focus_tools: BTreeMap<String, String>,
    subagent_aliases: BTreeMap<String, String>,
}

pub(super) fn insert_bounded<V>(map: &mut BTreeMap<String, V>, key: String, value: V) {
    if !map.contains_key(&key)
        && map.len() >= MAX_TRACKED_ASYNC
        && let Some(first) = map.keys().next().cloned()
    {
        map.remove(&first);
    }
    map.insert(key, value);
}

impl AsyncActivityState {
    pub(super) fn clear_turn(&mut self) {
        self.focus_tools.clear();
    }

    pub(super) fn remember_subagent_alias(&mut self, alias: String, track_id: String) {
        insert_bounded(&mut self.subagent_aliases, alias, track_id);
    }
}

pub(super) fn first_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        map.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    })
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

fn clipped_safe<const N: usize>(field: &'static str, raw: &str) -> Option<SafeText<N>> {
    SafeText::new(field, &clipped_clean::<N>(raw)?).ok()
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

fn tool_state_for_activity(state: SessionActivityState) -> ToolState {
    match state {
        SessionActivityState::Running => ToolState::InProgress,
        SessionActivityState::Completed => ToolState::Completed,
        SessionActivityState::Failed => ToolState::Failed,
        SessionActivityState::Cancelled => ToolState::Cancelled,
    }
}

fn turn_state_for_activity(state: SessionActivityState) -> TurnState {
    match state {
        SessionActivityState::Running => TurnState::Running,
        SessionActivityState::Completed => TurnState::Completed,
        SessionActivityState::Failed => TurnState::Failed,
        SessionActivityState::Cancelled => TurnState::Cancelled,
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
        } else {
            insert_bounded(
                &mut self.async_activity.tasks,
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

        let known_before = self.async_activity.subagent_aliases.contains_key(raw_id)
            || self.structural.collaborations.tracks.contains_key(raw_id);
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
        if self.terminal.is_some() && !known_before {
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
        let next_tool_state = tool_state_for_activity(state);
        let message = raw_prompt.and_then(|s| normalized_label_text::<16384>("message", s).ok());
        let model = raw_model.and_then(|s| normalized_label_text::<256>("model", s).ok());
        let track_exists = self
            .structural
            .collaborations
            .tracks
            .contains_key(&track_key);
        if !track_exists
            && self.structural.collaborations.tracks.len() >= MAX_TRACKED_ASYNC
            && let Some(oldest) = self.structural.collaborations.tracks.keys().next().cloned()
        {
            self.structural.collaborations.tracks.remove(&oldest);
        }
        let track = {
            let entry = self
                .structural
                .collaborations
                .tracks
                .entry(track_key.clone())
                .or_insert_with(|| CollaborationTrack {
                    state: next_tool_state,
                    label: label.clone(),
                    message: message.clone(),
                    model: model.clone(),
                    async_launched: !state.is_terminal(),
                });
            entry.state = next_tool_state;
            entry.label = label.clone();
            if let Some(m) = message {
                entry.message = Some(m);
            }
            if let Some(m) = model {
                entry.model = Some(m);
            }
            entry.async_launched = !state.is_terminal();
            entry.clone()
        };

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
                payload: NormalizedPayload::Text { text },
            });
        }
        events.push(AdapterEvent::ChildTurnStatus {
            child_thread_id: external_id.clone(),
            child_turn_id: turn_id,
            status: turn_state_for_activity(state),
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{
        profile::profile_for,
        translator::{AdapterEvent, StandardAcpTranslator},
    };
    use sage_acp_protocol::{
        intent::{
            SafeResourceRef, UnavailableResourceReason,
            session_event::{SessionActivityState, SessionScopedEvent},
        },
        lifecycle::TurnState,
    };

    struct DummyMapper;
    impl crate::translator::ResourceMapper for DummyMapper {
        fn map_existing(&self, _p: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
            Err(UnavailableResourceReason::Foreign)
        }
        fn map_missing_display(&self, _p: &str) -> Option<SafeResourceRef> {
            None
        }
    }

    #[test]
    fn async_task_and_subagent_updates_emit_activity_and_settle_post_turn() {
        let profile = profile_for("antigravity").expect("antigravity profile");
        let mut tr = StandardAcpTranslator::new(profile, "sess-1").unwrap();
        tr.begin_prompt("req-1").unwrap();

        let spawned = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "async_task_spawned",
                            "taskId": "bg-1",
                            "label": "Run cargo test",
                            "command": "cargo test --workspace"
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        assert!(spawned.iter().any(|e| matches!(
            e,
            AdapterEvent::Session(SessionScopedEvent::Activity(a))
                if a.kind.as_str() == "backgroundTask"
                && a.state == SessionActivityState::Running
                && a.command_line.as_ref().map(|c| c.as_str()) == Some("cargo test --workspace")
        )));

        let sub_spawn = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "subagent_spawned",
                            "subagentId": "sub-1",
                            "role": "Security Auditor"
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        assert!(sub_spawn.iter().any(|e| matches!(
            e,
            AdapterEvent::Session(SessionScopedEvent::Activity(a))
                if a.kind.as_str() == "subagent" && a.state == SessionActivityState::Running
        )));

        let _ = tr.translate_prompt_result_value(json!({
            "id": "req-1",
            "result": { "stopReason": "end_turn" }
        }));

        let sub_done = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "subagent_state_update",
                            "subagentId": "sub-1",
                            "state": "completed",
                            "rawOutput": "All checks green"
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        assert!(sub_done.iter().any(|e| matches!(
            e,
            AdapterEvent::ChildTurnStatus {
                status: TurnState::Completed,
                ..
            }
        )));
        assert!(sub_done.iter().any(|e| matches!(
            e,
            AdapterEvent::Session(SessionScopedEvent::Activity(a))
                if a.kind.as_str() == "subagent" && a.state == SessionActivityState::Completed
        )));
    }

    #[test]
    fn update_focus_emits_focus_activity_instead_of_generic_tool_row() {
        let profile = profile_for("antigravity").expect("antigravity profile");
        let mut tr = StandardAcpTranslator::new(profile, "sess-1").unwrap();
        tr.begin_prompt("req-1").unwrap();

        let events = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": "focus-1",
                            "name": "update_focus",
                            "rawInput": { "focus": "Auditing ACP async tasks" }
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        assert!(events.iter().any(|e| matches!(
            e,
            AdapterEvent::Session(SessionScopedEvent::Activity(a))
                if a.kind.as_str() == "focus"
                && a.label.as_str() == "Auditing ACP async tasks"
        )));
    }

    #[test]
    fn concurrent_subagents_do_not_alias_onto_first_track() {
        let profile = profile_for("antigravity").expect("antigravity profile");
        let mut tr = StandardAcpTranslator::new(profile, "sess-1").unwrap();
        tr.begin_prompt("req-1").unwrap();

        let first = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "subagent_spawned",
                            "subagentId": "sub-a",
                            "role": "Auditor A"
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        let second = tr
            .translate_notification_value(
                json!({
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "subagent_spawned",
                            "subagentId": "sub-b",
                            "role": "Auditor B"
                        }
                    }
                }),
                &DummyMapper,
            )
            .unwrap();
        let first_id = first.iter().find_map(|e| match e {
            AdapterEvent::Session(SessionScopedEvent::Activity(a)) => {
                Some(a.id.as_str().to_owned())
            }
            _ => None,
        });
        let second_id = second.iter().find_map(|e| match e {
            AdapterEvent::Session(SessionScopedEvent::Activity(a)) => {
                Some(a.id.as_str().to_owned())
            }
            _ => None,
        });
        assert_ne!(first_id, second_id);
    }
}
