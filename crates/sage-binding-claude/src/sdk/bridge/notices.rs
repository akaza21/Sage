use serde_json::Value;

use super::{BridgeEvent, Inbound, SdkBridge, commands::available_commands};
use sage_acp_core::{MessageFields, neutralized, redact_reply};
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
use sage_core::text::clip_utf8;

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
        let field = |key: &str| sdk.text(key);
        match field("subtype") {
            Some("init") => Self::startup_diagnostics(sdk, inbound),
            Some("status") => self.status(sdk, inbound),
            Some("compact_boundary") => {
                let meta = &sdk["compact_metadata"];
                let tokens = |key: &str| meta.number(key);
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
                    None,
                );
                inbound.push(BridgeEvent::CompactionNotice);
            }
            Some("thinking_tokens") => {
                if let Some(tokens) = sdk
                    .number("estimated_tokens")
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                {
                    inbound.push(BridgeEvent::Thought {
                        text: String::new(),
                        estimated_tokens: Some(tokens),
                    });
                }
            }
            Some("api_retry") => {
                let attempt = sdk.number("attempt").unwrap_or(1);
                let total = sdk.number("max_retries").unwrap_or(attempt);
                let status = sdk
                    .number("error_status")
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
                    None,
                );
            }
            Some("hook_started" | "hook_progress" | "hook_response") => hook(sdk, inbound),
            Some("task_started" | "task_progress" | "task_updated" | "task_notification") => {
                self.subagent_task(sdk, inbound);
                self.task(sdk, inbound);
            }
            Some("background_tasks_changed") => {
                if let Some(tasks) = sdk.list("tasks") {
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
                    push_notice(inbound, level, !high, text);
                }
            }
            Some("informational") => {
                let level = match field("level") {
                    Some("error") => SessionNoticeLevel::Error,
                    Some("warning") => SessionNoticeLevel::Warning,
                    _ => SessionNoticeLevel::Info,
                };
                if let Some(text) = field("content") {
                    push_notice(inbound, level, level != SessionNoticeLevel::Error, text);
                }
            }
            Some("model_refusal_fallback") => {
                if let (Some(from), Some(to)) = (field("original_model"), field("fallback_model")) {
                    let text = format!("Claude Code switched from {from} to {to} after a refusal.");
                    push_notice(inbound, SessionNoticeLevel::Warning, true, &text);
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
                    false,
                    &formatted.headline,
                );
            }
            Some("permission_denied") => {
                if let Some(tool) = field("tool_name") {
                    let text = format!("Claude Code's automatic review denied {tool}.");
                    push_notice(inbound, SessionNoticeLevel::Warning, false, &text);
                }
            }
            Some("session_writes_lost") => {
                push_notice(
                    inbound,
                    SessionNoticeLevel::Error,
                    false,
                    "Claude Code could not save this chat: the disk is full.",
                );
            }
            Some("local_command_output") => {
                if let Some(text) = field("content").filter(|text| !text.is_empty()) {
                    inbound.push(BridgeEvent::Text {
                        item_id: None,
                        text: text.to_owned(),
                        complete: false,
                    });
                }
            }
            Some("commands_changed") => {
                if sdk.get("commands").is_some()
                    && let Ok(commands) = available_commands(sdk)
                {
                    self.catalog_changed(commands, inbound);
                }
            }
            _ => {}
        }
    }

    pub(super) fn auth_status(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let error = sdk.text("error").map(str::trim).unwrap_or_default();
        if error.is_empty() || sdk.flag("isAuthenticating") == Some(true) {
            return;
        }
        let detail = prose(error, SESSION_NOTICE_TEXT_BYTES)
            .unwrap_or_else(|| "Claude Code requires sign-in.".to_owned());
        self.auth_error = Some(detail.clone());
        if self.prompt.is_some() {
            self.finish_auth_failure(&detail, inbound);
        } else if self.pending_session() {
            inbound.push(BridgeEvent::AuthRequired { detail });
        } else {
            push_named_notice(
                inbound,
                SessionNoticeLevel::Warning,
                "claude-auth-status",
                false,
                &detail,
            );
        }
    }

    fn status(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let compacting = sdk.text("status") == Some("compacting");
        if compacting != self.compacting {
            self.compacting = compacting;
            let failed = sdk.text("compact_result") == Some("failed");
            let state = match (compacting, failed) {
                (true, _) => SessionActivityState::Running,
                (false, true) => SessionActivityState::Failed,
                (false, false) => SessionActivityState::Completed,
            };
            let error = sdk.text("compact_error");
            activity(
                inbound,
                COMPACT_ACTIVITY,
                "compaction",
                "Compacting the conversation",
                state,
                error,
                None,
            );
        }
        let mode = sdk.text("permissionMode");
        let settings = self.settings.as_mut();
        let (Some(mode), Some(settings)) = (mode, settings) else {
            return;
        };
        if settings.has_mode(mode) && settings.mode != mode {
            settings.mode = mode.to_owned();
            inbound.push(BridgeEvent::ModeUpdated(mode.to_owned()));
        }
    }

    pub(super) fn end_retry(&mut self, inbound: &mut Inbound) {
        if std::mem::take(&mut self.retrying) {
            let label = "Retrying the request to Claude";
            let state = SessionActivityState::Completed;
            activity(inbound, RETRY_ACTIVITY, "retry", label, state, None, None);
        }
    }
}

fn hook(sdk: &Value, inbound: &mut Inbound) {
    let field = |key: &str| sdk.text(key);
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
        None,
    );
}

fn push_notice(inbound: &mut Inbound, level: SessionNoticeLevel, diagnostic: bool, text: &str) {
    add_notice(inbound, level, None, diagnostic, text);
}

fn push_named_notice(
    inbound: &mut Inbound,
    level: SessionNoticeLevel,
    id: &str,
    diagnostic: bool,
    text: &str,
) -> bool {
    RequiredText::new("noticeIdentity", clip(id, ID_BYTES))
        .is_ok_and(|id| add_notice(inbound, level, Some(id), diagnostic, text))
}

fn add_notice(
    inbound: &mut Inbound,
    level: SessionNoticeLevel,
    identity: Option<RequiredText<1024>>,
    diagnostic: bool,
    text: &str,
) -> bool {
    let text = prose(text, SESSION_NOTICE_TEXT_BYTES)
        .and_then(|text| RequiredText::new("noticeText", text).ok());
    let (Some(text), Ok(source)) = (text, RequiredText::new("noticeSource", SOURCE)) else {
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
    format!(
        "{}{CLIPPED}",
        clip_utf8(value, max.saturating_sub(CLIPPED.len()))
    )
}
