use super::super::{ActiveTurn, PiTranslator, TurnPhase};
use crate::acp::bindings::pi::{
    AdapterError, AdapterOutput, TerminalOutcome, protocol::CompactionSummary,
};
use sage_acp_protocol::intent::session_event::SessionActivityState;
use serde_json::Value;

impl PiTranslator {
    pub(super) fn session_turn(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        let turn = self.live_turn_any_phase()?;
        if matches!(
            turn.lifecycle.phase,
            TurnPhase::Reserved | TurnPhase::AwaitingAcknowledgment
        ) {
            return Err(AdapterError::EventSequence);
        }
        Ok(turn)
    }

    pub(super) fn agent_end(&mut self, value: &Value) -> Result<Vec<AdapterOutput>, AdapterError> {
        let assistant_messages: Vec<&Value> = value
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .collect();
        self.settle_injected();
        self.end_run(&assistant_messages)
    }

    pub(crate) fn note_dropped_frame(&mut self) {
        if let Some(turn) = self.active.as_mut() {
            turn.dropped_frame = true;
        }
    }

    /// Only between the items of a running model loop with no read outstanding, so the frame can
    /// only repeat what the stream already delivered, such as the run's `agent_end`.
    pub(crate) fn skips_oversize_frames(&self) -> bool {
        !self.awaits_large_response()
            && self.active.as_ref().is_some_and(|turn| {
                turn.lifecycle.phase == TurnPhase::ModelRunning
                    && !turn.reply_open
                    && !turn.compaction_active
                    && turn.tools.values().all(Option::is_some)
            })
    }

    pub(super) fn agent_start(&mut self) -> Result<Vec<AdapterOutput>, AdapterError> {
        // A retry or a continuation after compaction starts a new run, so a
        // previous run whose `agent_end` was dropped ends here first.
        let mut output = self.end_dropped_run()?;
        let turn = self.live_turn_any_phase()?;
        turn.lifecycle.start_model()?;
        turn.settlement_message = None;
        turn.last_reply = None;
        if let Some(attempt) = turn.retry_waiting.take() {
            output.push(AdapterOutput::Retry {
                attempt,
                max_attempts: None,
                state: SessionActivityState::Completed,
            });
        }
        output.push(AdapterOutput::TurnRunning {
            turn_key: turn.turn_key.clone(),
        });
        Ok(output)
    }

    fn end_dropped_run(&mut self) -> Result<Vec<AdapterOutput>, AdapterError> {
        let Some(turn) = self.active.as_mut() else {
            return Ok(Vec::new());
        };
        if turn.lifecycle.phase != TurnPhase::ModelRunning || !turn.dropped_frame {
            return Ok(Vec::new());
        }
        let reply = turn.last_reply.take();
        let messages: Vec<&Value> = reply.as_deref().into_iter().collect();
        self.end_run(&messages)
    }

    fn end_run(&mut self, messages: &[&Value]) -> Result<Vec<AdapterOutput>, AdapterError> {
        let turn = self.session_turn()?;
        turn.dropped_frame = false;
        if !turn.lifecycle.end_model()? {
            return Ok(vec![AdapterOutput::DuplicateIgnored]);
        }
        let last_message = messages.last().copied();
        turn.settlement_outcome = match last_message
            .and_then(|message| message.get("stopReason"))
            .and_then(Value::as_str)
        {
            Some("error") => TerminalOutcome::Failed,
            Some("aborted") => TerminalOutcome::Interrupted,
            _ => TerminalOutcome::Completed,
        };
        turn.settlement_message = if turn.settlement_outcome == TerminalOutcome::Failed {
            failure_detail(last_message.and_then(|message| message.get("errorMessage")))
                .or_else(|| turn.settlement_message.take())
        } else {
            None
        };
        let mut outputs = Vec::new();
        // The last assistant message reflects the current context-window fill.
        if let Some(usage) = last_message.and_then(|message| message.get("usage")) {
            let tokens = |key| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
            let input_raw = tokens("input");
            let output_tokens = tokens("output");
            let cache_read_tokens = tokens("cacheRead");
            let cache_write_tokens = tokens("cacheWrite");
            // Cached prompt tokens still occupy the context window.
            outputs.push(AdapterOutput::Usage {
                input_tokens: input_raw
                    .saturating_add(cache_read_tokens)
                    .saturating_add(cache_write_tokens),
                output_tokens,
            });
        }
        // Spend must aggregate every assistant round-trip in the turn so
        // multi-step tool turns never lose steps 1..N-1 tokens or cost.
        let mut total_input = 0_u64;
        let mut total_output = 0_u64;
        let mut total_cache_read = 0_u64;
        let mut total_cache_write = 0_u64;
        let mut total_cost = 0.0_f64;
        let mut has_cost = false;
        let mut has_usage = false;
        let mut model_id: Option<String> = None;
        let mut provider_id: Option<String> = None;
        for message in messages {
            if let Some(model) = message.get("model").and_then(Value::as_str) {
                model_id = Some(model.to_owned());
            }
            if let Some(provider) = message.get("provider").and_then(Value::as_str) {
                provider_id = Some(provider.to_owned());
            }
            let Some(usage) = message.get("usage") else {
                continue;
            };
            has_usage = true;
            let tokens = |key| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
            total_input = total_input.saturating_add(tokens("input"));
            total_output = total_output.saturating_add(tokens("output"));
            total_cache_read = total_cache_read.saturating_add(tokens("cacheRead"));
            total_cache_write = total_cache_write.saturating_add(tokens("cacheWrite"));
            if let Some(cost) = usage
                .pointer("/cost/total")
                .and_then(Value::as_f64)
                .filter(|c| c.is_finite() && *c >= 0.0)
            {
                has_cost = true;
                total_cost += cost;
            }
        }
        if has_usage && (has_cost || model_id.is_some() || provider_id.is_some()) {
            outputs.push(AdapterOutput::Spend(
                sage_acp_protocol::usage::TurnSpendReport {
                    input_tokens: total_input,
                    output_tokens: total_output,
                    cache_read_tokens: total_cache_read,
                    cache_write_tokens: total_cache_write,
                    cost_micros: None,
                    model_id,
                    provider_id,
                }
                .with_cost_usd(has_cost.then_some(total_cost))
                .sanitized(),
            ));
        }
        Ok(outputs)
    }

    pub(super) fn agent_settled(&mut self) -> Result<Vec<AdapterOutput>, AdapterError> {
        let turn = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
        if turn.lifecycle.terminal().is_some() {
            return Ok(vec![AdapterOutput::DuplicateIgnored]);
        }
        let mut output = self.end_dropped_run()?;
        let turn = self.active.as_ref().ok_or(AdapterError::StaleIntent)?;
        if turn.lifecycle.phase != TurnPhase::ModelEnded {
            return Err(AdapterError::EventSequence);
        }
        let outcome = if turn.retry_failed {
            TerminalOutcome::Failed
        } else {
            turn.settlement_outcome
        };
        output.extend(self.finish_turn(outcome)?);
        Ok(output)
    }

    pub(super) fn retry_start(
        &mut self,
        value: &Value,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let Some(attempt) = value
            .get("attempt")
            .and_then(Value::as_u64)
            .filter(|attempt| *attempt > 0)
        else {
            return Ok(vec![AdapterOutput::Absorbed]);
        };
        let turn = self.session_turn()?;
        if turn.retry_attempt == Some(attempt) {
            return Ok(vec![AdapterOutput::DuplicateIgnored]);
        }
        if turn.retry_notices >= 32 {
            turn.retry_attempt = Some(attempt);
            return Ok(vec![AdapterOutput::Absorbed]);
        }
        turn.retry_attempt = Some(attempt);
        turn.retry_notices += 1;
        turn.retry_failed = false;
        turn.retry_final_error = None;
        turn.settlement_message =
            failure_detail(value.get("errorMessage")).or_else(|| turn.settlement_message.take());
        let max_attempts = value
            .get("maxAttempts")
            .and_then(Value::as_u64)
            .filter(|maximum| *maximum >= attempt);
        turn.retry_waiting = Some(attempt);
        Ok(vec![
            AdapterOutput::AttemptFailed {
                attempt,
                max_attempts,
                message: turn.settlement_message.clone().unwrap_or_default(),
            },
            AdapterOutput::Retry {
                attempt,
                max_attempts,
                state: SessionActivityState::Running,
            },
        ])
    }

    pub(super) fn retry_end(&mut self, value: &Value) -> Result<Vec<AdapterOutput>, AdapterError> {
        let Some(success) = value.get("success").and_then(Value::as_bool) else {
            return Ok(vec![AdapterOutput::Absorbed]);
        };
        let turn = self.session_turn()?;
        let waited = turn.retry_waiting.take();
        if success {
            turn.settlement_message = None;
            turn.retry_attempt = None;
            turn.retry_failed = false;
            turn.retry_final_error = None;
        } else {
            turn.retry_failed = true;
            turn.retry_final_error = failure_detail(value.get("finalError"));
        }
        Ok(vec![waited.map_or(AdapterOutput::Absorbed, |attempt| {
            AdapterOutput::Retry {
                attempt,
                max_attempts: None,
                state: if success {
                    SessionActivityState::Completed
                } else {
                    SessionActivityState::Cancelled
                },
            }
        })])
    }
}

pub(super) fn failure_detail(value: Option<&Value>) -> Option<String> {
    failure_text(value?.as_str()?)
}

/// Pi's words for a failure, sanitized and bounded for display.
pub(in crate::acp::bindings::pi::translator) fn failure_text(detail: &str) -> Option<String> {
    let detail: String = detail
        .chars()
        .filter_map(|character| {
            if !character.is_control() || matches!(character, '\n' | '\t') {
                Some(character)
            } else {
                character.is_whitespace().then_some(' ')
            }
        })
        .collect();
    if detail.trim().is_empty() {
        return None;
    }
    // Pi's sign-in hint names its `/login` command. That word is Pi's own
    // command, not a path, so the text around it is redacted on its own and
    // the command is kept; anything else that looks like a path still goes.
    let mut shown = String::new();
    let mut rest = detail.trim();
    while let Some(index) = pi_command_at(rest) {
        shown.push_str(&crate::acp::redaction::sanitize_diagnostic_text(
            &rest[..index],
        ));
        shown.push_str(PI_SIGN_IN_COMMAND);
        rest = &rest[index + PI_SIGN_IN_COMMAND.len()..];
    }
    shown.push_str(&crate::acp::redaction::sanitize_diagnostic_text(rest));
    bound_detail(shown.trim())
}

const PI_SIGN_IN_COMMAND: &str = "/login";
const DETAIL_CHARS: usize = 512;

/// The next `/login` that stands as a word of its own: after the start or a
/// space, and before the end, a space or sentence punctuation.
fn pi_command_at(text: &str) -> Option<usize> {
    text.match_indices(PI_SIGN_IN_COMMAND)
        .map(|(index, _)| index)
        .find(|&index| {
            let before = text[..index].chars().next_back();
            let after = text[index + PI_SIGN_IN_COMMAND.len()..].chars().next();
            before.is_none_or(char::is_whitespace)
                && after.is_none_or(|next| {
                    next.is_whitespace() || matches!(next, '.' | ',' | ';' | ')')
                })
        })
}

/// The shared terminal-detail bound, applied after the hint is put back.
fn bound_detail(detail: &str) -> Option<String> {
    if detail.is_empty() {
        return None;
    }
    if detail.chars().count() <= DETAIL_CHARS {
        return Some(detail.to_owned());
    }
    let mut bounded: String = detail.chars().take(DETAIL_CHARS - 1).collect();
    bounded.push('…');
    Some(bounded)
}

pub(super) fn summary_retry(value: &Value) -> AdapterOutput {
    let attempt = |key| value.get(key).and_then(Value::as_u64).unwrap_or(1);
    let reason = super::display_text(value.get("errorMessage"), 512)
        .map_or_else(String::new, |reason| format!(": {reason}"));
    let text = Value::String(format!(
        "Pi is retrying a summary (attempt {} of {}){reason}",
        attempt("attempt"),
        attempt("maxAttempts"),
    ));
    super::diagnostic_notice(super::SessionNoticeLevel::Warning, "Pi", Some(&text))
}

impl ActiveTurn {
    /// Settles what the turn left open as it ends: a thought, a reply Pi
    /// never closed, which is then shown whole, a compaction, or a wait to
    /// retry, whose activity row must not stay running in the chat.
    pub(in crate::acp::bindings::pi::translator) fn close_open_output(
        &mut self,
        outcome: TerminalOutcome,
    ) -> Vec<AdapterOutput> {
        let mut closed = Vec::new();
        if self.thought_active {
            self.thought_active = false;
            closed.push(AdapterOutput::ThoughtCompleted { outcome });
        }
        if std::mem::take(&mut self.reply_open) {
            closed.push(AdapterOutput::TextCompleted {
                external_id: None,
                outcome,
            });
        }
        if self.compaction_active {
            self.compaction_active = false;
            closed.push(match outcome {
                TerminalOutcome::Failed => AdapterOutput::CompactionFailed,
                TerminalOutcome::Completed
                | TerminalOutcome::Cancelled
                | TerminalOutcome::Interrupted => AdapterOutput::CompactionInterrupted,
            });
        }
        if let Some(attempt) = self.retry_waiting.take() {
            closed.push(AdapterOutput::Retry {
                attempt,
                max_attempts: None,
                state: SessionActivityState::Cancelled,
            });
        }
        closed
    }
}

pub(super) fn compaction_summary(value: &Value) -> CompactionSummary {
    let result = value.get("result");
    CompactionSummary {
        reason: super::display_text(value.get("reason"), 64),
        tokens_before: result
            .and_then(|result| result.get("tokensBefore"))
            .and_then(Value::as_u64),
        estimated_tokens_after: result
            .and_then(|result| result.get("estimatedTokensAfter"))
            .or_else(|| value.get("estimatedTokensAfter"))
            .and_then(Value::as_u64),
    }
}
