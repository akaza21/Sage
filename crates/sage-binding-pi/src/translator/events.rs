use serde_json::Value;

mod injected;
pub(super) use injected::injected_digest;
mod message;
mod permission;
mod tool_result;
mod turn;
pub(super) use turn::failure_text;

use super::{ActiveTurn, PiTranslator, TurnPhase};
use crate::{
    decode::{bounded_string, external_id, redact_structured_text},
    protocol::{AdapterError, AdapterOutput, TerminalOutcome},
};
use sage_acp_core::{clip_display, neutralized};
use sage_acp_protocol::intent::session_event::{
    SESSION_NOTICE_TEXT_BYTES, SESSION_TITLE_BYTES, SessionNoticeLevel,
};

impl PiTranslator {
    pub(super) fn ingest_event(
        &mut self,
        kind: &str,
        value: &Value,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        match kind {
            "thinking_level_changed" => return Ok(vec![AdapterOutput::ConfigurationChanged]),
            "queue_update" | "entry_appended" => return Ok(vec![AdapterOutput::LateIgnored]),
            "session_info_changed" => {
                return Ok(vec![
                    display_text(value.get("name"), SESSION_TITLE_BYTES)
                        .map_or(AdapterOutput::LateIgnored, AdapterOutput::Title),
                ]);
            }
            "summarization_retry_scheduled" => return Ok(vec![turn::summary_retry(value)]),
            "extension_error" => {
                return Ok(vec![notice(
                    SessionNoticeLevel::Error,
                    "Pi extension",
                    value.get("error"),
                )]);
            }
            _ => {}
        }
        if kind == "extension_ui_request" {
            return self.extension_request(value);
        }
        if self.active.is_none() {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        if kind != "agent_settled"
            && self
                .active
                .as_ref()
                .is_some_and(|turn| turn.lifecycle.terminal().is_some())
        {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        if !matches!(kind, "agent_end" | "agent_settled")
            && self
                .active
                .as_ref()
                .is_some_and(|turn| turn.authority_denied)
        {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        if matches!(kind, "turn_start" | "turn_end" | "bash_execution_update")
            || kind.starts_with("summarization_retry_")
        {
            return Ok(vec![AdapterOutput::Absorbed]);
        }
        match kind {
            "agent_start" => self.agent_start(),
            "agent_end" => self.agent_end(value),
            "agent_settled" => self.agent_settled(),
            "auto_retry_start" => self.retry_start(value),
            "auto_retry_end" => self.retry_end(value),
            "message_start" => {
                if !assistant_message(value) {
                    self.live_turn_any_phase()?;
                    return Ok(vec![AdapterOutput::Absorbed]);
                }
                self.live_turn()?;
                self.live_turn()?.reply_open = true;
                Ok(vec![AdapterOutput::TextStarted {
                    external_id: message_id(value)?,
                }])
            }
            "message_update" => self.message_update(value),
            "message_end" => self.message_end(value),
            "tool_execution_start" => self.tool_start(value),
            "tool_execution_update" => self.tool_update(value),
            "tool_execution_end" => self.tool_end(value),
            "compaction_start" => {
                let turn = self.session_turn()?;
                if turn.compaction_active {
                    return Ok(vec![AdapterOutput::DuplicateIgnored]);
                }
                turn.compaction_active = true;
                Ok(vec![AdapterOutput::CompactionStarted])
            }
            "compaction_end" => {
                let turn = self.session_turn()?;
                let aborted = value.get("aborted").and_then(Value::as_bool) == Some(true);
                let failed = value.get("errorMessage").is_some()
                    || !value.get("result").is_some_and(Value::is_object);
                let mut output = Vec::new();
                if !turn.compaction_active {
                    if !aborted && !failed {
                        return Ok(vec![AdapterOutput::LateIgnored]);
                    }
                    output.push(AdapterOutput::CompactionStarted);
                }
                turn.compaction_active = false;
                output.push(if aborted {
                    AdapterOutput::CompactionInterrupted
                } else if failed {
                    AdapterOutput::CompactionFailed
                } else {
                    AdapterOutput::CompactionCompleted(turn::compaction_summary(value))
                });

                if failed && !aborted && turn.lifecycle.is_command() {
                    let reason = value.get("errorMessage");
                    output.push(notice(SessionNoticeLevel::Warning, "Pi", reason));
                    turn.compaction_failure_shown = true;
                }
                Ok(output)
            }
            _ => self.unknown_event(kind),
        }
    }

    fn unknown_event(&mut self, kind: &str) -> Result<Vec<AdapterOutput>, AdapterError> {
        let turn = self.live_turn_any_phase()?;
        if turn.unknown_kinds.contains(kind) {
            return Ok(vec![AdapterOutput::Absorbed]);
        }
        if turn.unknown_kinds.len() >= super::UNKNOWN_KINDS_PER_TURN {
            return Ok(vec![
                if std::mem::replace(&mut turn.unknown_suppression_emitted, true) {
                    AdapterOutput::Absorbed
                } else {
                    AdapterOutput::UnknownEventsSuppressed
                },
            ]);
        }
        turn.unknown_kinds.insert(kind.to_owned());
        Ok(vec![AdapterOutput::Unsupported {
            kind: redact_structured_text(kind),
        }])
    }

    fn live_turn(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        let turn = self.live_turn_any_phase()?;
        if turn.lifecycle.phase != TurnPhase::ModelRunning {
            return Err(AdapterError::EventSequence);
        }
        Ok(turn)
    }

    fn live_turn_any_phase(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        let turn = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
        if turn.lifecycle.terminal().is_some() {
            return Err(AdapterError::StaleIntent);
        }
        Ok(turn)
    }

    pub(super) fn finish_turn(
        &mut self,
        incoming: TerminalOutcome,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        if self
            .active
            .as_ref()
            .is_some_and(|turn| turn.lifecycle.terminal().is_none())
        {
            self.close_config_requests();
        }
        let turn = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
        let denied = turn.authority_denied;
        let incoming = if denied {
            TerminalOutcome::Interrupted
        } else {
            incoming
        };
        let ended = turn.lifecycle.phase == TurnPhase::ModelEnded;
        match turn.lifecycle.settle(incoming)? {
            None => Ok(vec![AdapterOutput::DuplicateIgnored]),
            Some(settled) => {
                self.pending_ui = None;

                let incoming = if denied {
                    TerminalOutcome::Interrupted
                } else {
                    settled
                };
                let mut events = Vec::new();
                if incoming == TerminalOutcome::Failed && ended {
                    let message = turn
                        .retry_final_error
                        .take()
                        .or_else(|| turn.settlement_message.take());
                    events.push(AdapterOutput::FailureDetail { message });
                }
                events.extend(turn.close_open_output(incoming));
                events.push(AdapterOutput::TurnTerminal {
                    turn_key: turn.turn_key.clone(),
                    outcome: incoming,
                });
                Ok(events)
            }
        }
    }

    pub(super) fn close_config_requests(&mut self) {
        self.closed_config_requests.extend(
            self.pending
                .iter()
                .filter(|(_, request)| request.kind.is_config())
                .map(|(id, _)| id.clone()),
        );
    }

    fn complete_thought(&mut self, outcome: TerminalOutcome) -> Vec<AdapterOutput> {
        if let Some(turn) = self.active.as_mut()
            && std::mem::take(&mut turn.thought_active)
        {
            vec![AdapterOutput::ThoughtCompleted { outcome }]
        } else {
            Vec::new()
        }
    }
}

impl PiTranslator {
    pub(crate) fn latch_authority_denial(&mut self) {
        self.close_config_requests();
        if let Some(turn) = self.active.as_mut() {
            turn.authority_denied = true;
        }
        self.pending_ui = None;
    }
}

fn display_text(value: Option<&Value>, max: usize) -> Option<String> {
    let text = neutralized(value?.as_str()?, true);
    let text = clip_display(redact_structured_text(&text).trim(), max);
    (!text.is_empty()).then_some(text)
}

pub(super) fn notice(
    level: SessionNoticeLevel,
    source: &'static str,
    text: Option<&Value>,
) -> AdapterOutput {
    display_text(text, SESSION_NOTICE_TEXT_BYTES).map_or(AdapterOutput::Absorbed, |text| {
        AdapterOutput::Notice {
            level,
            source,
            text,
        }
    })
}

pub(super) fn diagnostic_notice(
    level: SessionNoticeLevel,
    source: &'static str,
    text: Option<&Value>,
) -> AdapterOutput {
    display_text(text, SESSION_NOTICE_TEXT_BYTES).map_or(AdapterOutput::Absorbed, |text| {
        AdapterOutput::DiagnosticNotice {
            level,
            source,
            text,
        }
    })
}

fn message_id(value: &Value) -> Result<Option<String>, AdapterError> {
    let field = value
        .get("message")
        .and_then(|m| m.get("id"))
        .or_else(|| value.get("messageId"))
        .or_else(|| value.get("message_id"));
    external_id(field)
}

fn assistant_message(value: &Value) -> bool {
    value
        .get("message")
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        .is_none_or(|r| r == "assistant")
}
