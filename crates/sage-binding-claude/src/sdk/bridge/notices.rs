use serde_json::{Value, json};

use super::{AuthFailureKind, BridgeEvent, Inbound, SdkBridge};
use sage_acp_core::{neutralized, redact_reply};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ModelId,
        session_event::{
            SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES,
            SESSION_ACTIVITY_PROGRESS_BYTES, SESSION_NOTICE_TEXT_BYTES, SessionActivity,
            SessionActivityState, SessionNotice, SessionNoticeLevel, SessionScopedEvent,
        },
    },
};

mod startup;

const SOURCE: &str = "claude code";
const RETRY_ACTIVITY: &str = "claude-api-retry";
const COMPACT_ACTIVITY: &str = "claude-compaction";
pub(super) const ID_BYTES: usize = 256;
pub(super) const TASK_PREFIX: &str = "task:";
const CLIPPED: &str = "\u{2026}";
pub(super) const MAX_STARTUP_NOTICES: usize = 16;

impl SdkBridge {
    pub(super) fn system(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let field = |key: &str| sdk.get(key).and_then(Value::as_str);
        match field("subtype") {
            Some("init") => self.startup_diagnostics(sdk, inbound),
            Some("status") => self.status(sdk, inbound),
            Some("compact_boundary") => {
                let meta = &sdk["compact_metadata"];
                let tokens = |key: &str| meta.get(key).and_then(Value::as_u64);
                self.compacting = false;
                self.context_tokens = tokens("post_tokens");
                self.report_context(self.context_tokens.unwrap_or(0), inbound);
                let progress = match (tokens("pre_tokens"), tokens("post_tokens")) {
                    (Some(before), Some(after)) => {
                        Some(format!("{before} \u{2192} {after} tokens"))
                    }
                    (Some(before), None) => Some(format!("{before} tokens before")),
                    (None, Some(after)) => Some(format!("{after} tokens after")),
                    (None, None) => None,
                };
                activity(
                    inbound,
                    COMPACT_ACTIVITY,
                    "compaction",
                    "Context compacted",
                    SessionActivityState::Completed,
                    progress.as_deref(),
                );
                inbound.events.push(BridgeEvent::CompactionNotice);
            }
            Some("thinking_tokens") => {
                if let Some(tokens) = sdk
                    .get("estimated_tokens")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                {
                    inbound.events.push(BridgeEvent::Thought {
                        text: String::new(),
                        estimated_tokens: Some(tokens),
                    });
                }
            }
            Some("api_retry") => {
                let attempt = sdk.get("attempt").and_then(Value::as_u64).unwrap_or(1);
                let total = sdk
                    .get("max_retries")
                    .and_then(Value::as_u64)
                    .unwrap_or(attempt);
                let status = sdk
                    .get("error_status")
                    .and_then(Value::as_u64)
                    .map(|status| format!(" (HTTP {status})"))
                    .unwrap_or_default();
                self.retrying = true;
                activity(
                    inbound,
                    RETRY_ACTIVITY,
                    "retry",
                    &format!("Retrying the request to Claude{status}"),
                    SessionActivityState::Running,
                    Some(&format!("Attempt {attempt} of {total}")),
                );
            }
            Some("hook_started" | "hook_progress" | "hook_response") => hook(sdk, inbound),
            Some("task_started" | "task_progress" | "task_updated" | "task_notification") => {
                self.subagent_task(sdk, inbound);
                self.task(sdk, inbound);
            }
            Some("background_tasks_changed") => {
                if let Some(tasks) = sdk.get("tasks").and_then(Value::as_array) {
                    for entry in tasks.iter().take(64) {
                        self.task(entry, inbound);
                    }
                }
            }
            Some("notification") => {
                let high = matches!(field("priority"), Some("high" | "immediate"));
                let level = if high {
                    SessionNoticeLevel::Warning
                } else {
                    SessionNoticeLevel::Info
                };
                if let Some(text) = field("text") {
                    push_notice(inbound, level, None, !high, text);
                }
            }
            Some("informational") => {
                let level = match field("level") {
                    Some("error") => SessionNoticeLevel::Error,
                    Some("warning") => SessionNoticeLevel::Warning,
                    _ => SessionNoticeLevel::Info,
                };
                if let Some(text) = field("content") {
                    push_notice(
                        inbound,
                        level,
                        None,
                        level != SessionNoticeLevel::Error,
                        text,
                    );
                }
            }
            Some("model_refusal_fallback") => {
                if let (Some(from), Some(to)) = (field("original_model"), field("fallback_model")) {
                    let text = format!("Claude Code switched from {from} to {to} after a refusal.");
                    push_notice(inbound, SessionNoticeLevel::Warning, None, true, &text);
                    if let Ok(model_id) = ModelId::new("modelId", clip(to, ID_BYTES)) {
                        inbound
                            .session
                            .push(SessionScopedEvent::TurnModel { model_id });
                    }
                }
            }
            Some("model_refusal_no_fallback") => {
                let raw = field("content").unwrap_or("Claude declined to answer this request.");
                let formatted = sage_acp_core::format_provider_error(raw);
                push_notice(
                    inbound,
                    SessionNoticeLevel::Error,
                    None,
                    false,
                    &formatted.headline,
                );
            }
            Some("permission_denied") => {
                if let Some(tool) = field("tool_name") {
                    let text = format!("Claude Code's automatic review denied {tool}.");
                    push_notice(inbound, SessionNoticeLevel::Warning, None, false, &text);
                }
            }
            Some("session_writes_lost") => {
                push_notice(
                    inbound,
                    SessionNoticeLevel::Error,
                    None,
                    false,
                    "Claude Code could not save this chat: the disk is full.",
                );
            }
            Some("local_command_output") => {
                if let Some(text) = field("content").filter(|text| !text.is_empty()) {
                    inbound.events.push(BridgeEvent::Text {
                        item_id: None,
                        text: text.to_owned(),
                        complete: false,
                    });
                }
            }
            Some("commands_changed") => {
                if let Some(commands) = sdk.get("commands")
                    && let Ok(commands) =
                        super::commands::available_commands(&json!({"commands": commands}))
                {
                    let event = self.catalog_update(commands);
                    inbound.events.push(event);
                }
            }
            _ => {}
        }
    }

    pub(super) fn auth_status(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(error) = sdk
            .get("error")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|error| !error.is_empty())
        else {
            return;
        };
        if sdk.get("isAuthenticating").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let detail = prose(error, SESSION_NOTICE_TEXT_BYTES)
            .unwrap_or_else(|| "Claude Code requires sign-in.".to_owned());
        self.auth_error = Some(AuthFailureKind::AuthStatus(detail.clone()));
        if self.prompt.is_some() {
            self.finish_auth_failure(&detail, inbound);
        } else if self.pending_session() {
            inbound.events.push(BridgeEvent::AuthRequired { detail });
        } else {
            push_notice(
                inbound,
                SessionNoticeLevel::Warning,
                Some("claude-auth-status"),
                false,
                &detail,
            );
        }
    }

    fn status(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let compacting = sdk.get("status").and_then(Value::as_str) == Some("compacting");
        if compacting != self.compacting {
            self.compacting = compacting;
            let failed = sdk.get("compact_result").and_then(Value::as_str) == Some("failed");
            let state = match (compacting, failed) {
                (true, _) => SessionActivityState::Running,
                (false, true) => SessionActivityState::Failed,
                (false, false) => SessionActivityState::Completed,
            };
            let error = sdk.get("compact_error").and_then(Value::as_str);
            activity(
                inbound,
                COMPACT_ACTIVITY,
                "compaction",
                "Compacting the conversation",
                state,
                error,
            );
        }
        let mode = sdk.get("permissionMode").and_then(Value::as_str);
        let settings = self.settings.as_mut();
        let (Some(mode), Some(settings)) = (mode, settings) else {
            return;
        };
        if settings.has_mode(mode) && settings.mode != mode {
            settings.mode = mode.to_owned();
            inbound
                .events
                .push(BridgeEvent::ModeUpdated(mode.to_owned()));
        }
    }

    pub(super) fn end_retry(&mut self, inbound: &mut Inbound) {
        if std::mem::take(&mut self.retrying) {
            let label = "Retrying the request to Claude";
            let state = SessionActivityState::Completed;
            activity(inbound, RETRY_ACTIVITY, "retry", label, state, None);
        }
    }
}

fn hook(sdk: &Value, inbound: &mut Inbound) {
    let field = |key: &str| sdk.get(key).and_then(Value::as_str);
    let (Some(id), Some(name)) = (field("hook_id"), field("hook_name")) else {
        return;
    };
    let state = match (field("subtype"), field("outcome")) {
        (Some("hook_response"), Some("success")) => SessionActivityState::Completed,
        (Some("hook_response"), Some("cancelled")) => SessionActivityState::Cancelled,
        (Some("hook_response"), _) => SessionActivityState::Failed,
        _ => SessionActivityState::Running,
    };
    let label = match field("hook_event") {
        Some(event) => format!("Hook {name} ({event})"),
        None => format!("Hook {name}"),
    };
    let output = field("stderr")
        .filter(|text| !text.trim().is_empty() && state == SessionActivityState::Failed)
        .or_else(|| field("output").filter(|text| !text.trim().is_empty()));
    activity(
        inbound,
        &format!("hook:{id}"),
        "hook",
        &label,
        state,
        output,
    );
}

pub(super) fn push_notice(
    inbound: &mut Inbound,
    level: SessionNoticeLevel,
    id: Option<&str>,
    diagnostic: bool,
    text: &str,
) -> bool {
    let identity = match id {
        Some(raw) => match RequiredText::new("noticeIdentity", clip(raw, ID_BYTES)) {
            Ok(id) => Some(id),
            Err(_) => return false,
        },
        None => None,
    };
    let Some(text) = prose(text, SESSION_NOTICE_TEXT_BYTES) else {
        return false;
    };
    let (Ok(text), Ok(source)) = (
        RequiredText::new("noticeText", text),
        RequiredText::new("noticeSource", SOURCE.to_owned()),
    ) else {
        return false;
    };
    inbound
        .session
        .push(SessionScopedEvent::Notice(SessionNotice {
            usage_limit: None,
            identity,
            diagnostic,
            level,
            text,
            source: Some(source),
        }));
    true
}

pub(super) fn activity(
    inbound: &mut Inbound,
    id: &str,
    kind: &'static str,
    label: &str,
    state: SessionActivityState,
    progress: Option<&str>,
) {
    activity_with_command(inbound, id, kind, label, state, progress, None);
}

pub(super) fn activity_with_command(
    inbound: &mut Inbound,
    id: &str,
    kind: &'static str,
    label: &str,
    state: SessionActivityState,
    progress: Option<&str>,
    command_line: Option<&str>,
) {
    let id_is_task = id.starts_with(TASK_PREFIX) && id.len() <= ID_BYTES;
    let (Ok(id), Ok(kind), Some(Ok(label))) = (
        sage_acp_protocol::intent::ExternalId::new("activityId", clip(id, ID_BYTES)),
        RequiredText::new("activityKind", kind.to_owned()),
        prose(label, SESSION_ACTIVITY_LABEL_BYTES)
            .map(|label| RequiredText::new("activityLabel", label)),
    ) else {
        return;
    };
    let progress = progress
        .and_then(|text| prose(text, SESSION_ACTIVITY_PROGRESS_BYTES))
        .and_then(|text| RequiredText::new("activityProgress", text).ok());
    let command_line = command_line
        .and_then(|text| prose(text, SESSION_ACTIVITY_COMMAND_LINE_BYTES))
        .and_then(|text| sage_acp_protocol::contract::SafeText::new("commandLine", text).ok());
    inbound
        .session
        .push(SessionScopedEvent::Activity(SessionActivity {
            id,
            kind,
            label,
            state,
            progress,
            command_line,
            stoppable: id_is_task,
            in_previous_turn: false,
        }));
}

pub(super) fn prose(text: &str, max: usize) -> Option<String> {
    let text = neutralized(text, true);
    let text = clip(text.trim(), max);
    let text = redact_reply("sessionNotice", &text, max.saturating_mul(2)).ok()?;
    let text = clip(text.trim(), max);
    (!text.is_empty()).then_some(text)
}

pub(in crate::sdk) fn clip(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_owned();
    }
    let mut end = max.saturating_sub(CLIPPED.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CLIPPED}", &value[..end])
}
