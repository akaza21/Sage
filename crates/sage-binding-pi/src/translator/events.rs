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
    decode::{external_id, first_field, redact_structured_text},
    protocol::{AdapterError, AdapterOutput},
};
use sage_acp_core::{clip_display, neutralized};
use sage_acp_protocol::{
    intent::session_event::{SESSION_NOTICE_TEXT_BYTES, SessionNoticeLevel},
    lifecycle::TurnState,
};

type Outputs = Result<Vec<AdapterOutput>, AdapterError>;

fn only(output: AdapterOutput) -> Outputs {
    Ok(vec![output])
}

impl PiTranslator {
    pub(super) fn ingest_event(&mut self, kind: &str, value: &Value) -> Outputs {
        match kind {
            "thinking_level_changed" => return only(AdapterOutput::ConfigurationChanged),
            "queue_update" | "entry_appended" | "session_info_changed" => {
                return only(AdapterOutput::LateIgnored);
            }
            "summarization_retry_scheduled" => return only(turn::summary_retry(value)),
            "extension_error" => {
                let reason = value.get("error");
                return only(notice(SessionNoticeLevel::Error, "Pi extension", reason));
            }
            "extension_ui_request" => return self.extension_request(value),
            _ => {}
        }
        let ignored = match kind {
            "agent_settled" => self.active.is_none(),
            "agent_end" => self.running().is_none(),
            _ => self.running().is_none() || self.denied(),
        };
        if ignored {
            return only(AdapterOutput::LateIgnored);
        }
        if matches!(kind, "turn_start" | "turn_end" | "bash_execution_update")
            || kind.starts_with("summarization_retry_")
        {
            return only(AdapterOutput::Absorbed);
        }
        match kind {
            "agent_start" => self.agent_start(),
            "agent_end" => self.agent_end(value),
            "agent_settled" => self.agent_settled(),
            "auto_retry_start" => self.retry_start(value),
            "auto_retry_end" => self.retry_end(value),
            "message_start" if !assistant_message(value) => only(AdapterOutput::Absorbed),
            "message_start" => {
                self.live_turn()?.reply_open = true;
                let external_id = message_id(value)?;
                only(AdapterOutput::TextStarted { external_id })
            }
            "message_update" => self.message_update(value),
            "message_end" => self.message_end(value),
            "tool_execution_start" => self.tool_start(value),
            "tool_execution_update" => self.tool_update(value),
            "tool_execution_end" => self.tool_end(value),
            "compaction_start" => only(
                if std::mem::replace(&mut self.session_turn()?.compaction_active, true) {
                    AdapterOutput::DuplicateIgnored
                } else {
                    AdapterOutput::CompactionStarted
                },
            ),
            "compaction_end" => self.compaction_end(value),
            _ => self.unknown_event(kind),
        }
    }

    fn unknown_event(&mut self, kind: &str) -> Outputs {
        let turn = self.live_turn_any_phase()?;
        only(if turn.unknown_kinds.contains(kind) {
            AdapterOutput::Absorbed
        } else if turn.unknown_kinds.len() < super::UNKNOWN_KINDS_PER_TURN {
            turn.unknown_kinds.insert(kind.to_owned());
            AdapterOutput::Unsupported {
                kind: redact_structured_text(kind),
            }
        } else if std::mem::replace(&mut turn.unknown_suppression_emitted, true) {
            AdapterOutput::Absorbed
        } else {
            AdapterOutput::UnknownEventsSuppressed
        })
    }

    fn live_turn(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        let turn = self.live_turn_any_phase()?;
        if turn.lifecycle.phase != TurnPhase::ModelRunning {
            return Err(AdapterError::EventSequence);
        }
        Ok(turn)
    }

    fn live_turn_any_phase(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        self.active
            .as_mut()
            .filter(|turn| !turn.settled())
            .ok_or(AdapterError::StaleIntent)
    }

    pub(super) fn finish_turn(&mut self, incoming: TurnState) -> Outputs {
        if self.running().is_some() {
            self.close_config_requests();
        }
        let denied = self.denied();
        let turn = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
        let kept = |outcome| {
            if denied {
                TurnState::Interrupted
            } else {
                outcome
            }
        };
        let ended = turn.lifecycle.phase == TurnPhase::ModelEnded;
        let Some(settled) = turn.lifecycle.settle(kept(incoming))? else {
            return only(AdapterOutput::DuplicateIgnored);
        };
        self.pending_ui = None;
        let outcome = kept(settled);
        let mut events = Vec::new();
        if outcome == TurnState::Failed && ended {
            let message =
                (turn.retry.final_error.take()).or_else(|| turn.settlement_message.take());
            events.push(AdapterOutput::FailureDetail { message });
        }
        events.extend(turn.close_open_output(outcome));
        events.push(AdapterOutput::TurnTerminal {
            turn_key: turn.turn_key.clone(),
            outcome,
        });
        Ok(events)
    }

    pub(super) fn close_config_requests(&mut self) {
        for pending in self.pending.values_mut() {
            pending.closed |= pending.request.is_config();
        }
    }

    fn complete_thought(&mut self, outcome: TurnState) -> Option<AdapterOutput> {
        let turn = self.active.as_mut()?;
        std::mem::take(&mut turn.thought_active)
            .then_some(AdapterOutput::ThoughtCompleted { outcome })
    }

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

fn clean(text: &str, max: usize) -> String {
    clip_display(&redact_structured_text(&neutralized(text, true)), max)
}

fn notice(level: SessionNoticeLevel, source: &'static str, text: Option<&Value>) -> AdapterOutput {
    display_text(text, SESSION_NOTICE_TEXT_BYTES).map_or(AdapterOutput::Absorbed, |text| {
        AdapterOutput::Notice {
            level,
            source,
            text,
            diagnostic: false,
        }
    })
}

fn message_id(value: &Value) -> Result<Option<String>, AdapterError> {
    let own = value.get("message").and_then(|message| message.get("id"));
    external_id(own.or_else(|| first_field(value, &["messageId", "message_id"])))
}

fn assistant_message(value: &Value) -> bool {
    value["message"]["role"]
        .as_str()
        .is_none_or(|role| role == "assistant")
}
