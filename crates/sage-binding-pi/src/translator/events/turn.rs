use super::{
    super::{ActiveTurn, PiTranslator, TurnPhase},
    Outputs, only,
};
use crate::{AdapterError, AdapterOutput};
use sage_acp_core::MessageFields;
use sage_acp_protocol::{
    intent::session_event::{SessionActivityState, SessionNoticeLevel},
    lifecycle::TurnState,
    usage::TurnSpendReport,
};
use serde_json::Value;

const RETRIES_SHOWN_PER_TURN: u8 = 32;

fn retry(attempt: u64, max_attempts: Option<u64>, state: SessionActivityState) -> AdapterOutput {
    AdapterOutput::Retry {
        attempt,
        max_attempts,
        state,
    }
}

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

    pub(super) fn agent_end(&mut self, value: &Value) -> Outputs {
        let messages = value.list("messages").into_iter().flatten();
        let replies: Vec<&Value> = messages
            .filter(|message| message.text("role") == Some("assistant"))
            .collect();
        self.settle_injected();
        self.end_run(&replies)
    }

    pub(crate) fn note_dropped_frame(&mut self) {
        if let Some(turn) = self.active.as_mut() {
            turn.dropped_frame = true;
        }
    }

    pub(super) fn agent_start(&mut self) -> Outputs {
        let mut output = self.end_dropped_run()?;
        let turn = self.live_turn_any_phase()?;
        turn.lifecycle.start_model()?;
        turn.settlement_message = None;
        turn.last_reply = None;
        let waited = turn.retry.waiting.take();
        output.extend(waited.map(|attempt| retry(attempt, None, SessionActivityState::Completed)));
        output.push(AdapterOutput::TurnRunning {
            turn_key: turn.turn_key.clone(),
        });
        Ok(output)
    }

    fn end_dropped_run(&mut self) -> Outputs {
        let dropped = self
            .active
            .as_mut()
            .filter(|turn| turn.lifecycle.phase == TurnPhase::ModelRunning && turn.dropped_frame);
        let Some(turn) = dropped else {
            return Ok(Vec::new());
        };
        let reply = turn.last_reply.take();
        self.end_run(&reply.as_deref().into_iter().collect::<Vec<_>>())
    }

    fn end_run(&mut self, replies: &[&Value]) -> Outputs {
        let turn = self.session_turn()?;
        turn.dropped_frame = false;
        if !turn.lifecycle.end_model()? {
            return only(AdapterOutput::DuplicateIgnored);
        }
        let last = replies.last().copied().unwrap_or(&Value::Null);
        let outcome = reply_outcome(last);
        turn.settlement_outcome = Some(outcome);
        let kept = turn.settlement_message.take();
        turn.settlement_message = (outcome == TurnState::Failed)
            .then(|| failure_detail(last.get("errorMessage")).or(kept))
            .flatten();
        let usage = last.get("usage").map(|usage| {
            let tokens = |key| usage.number(key).unwrap_or(0);
            AdapterOutput::Usage {
                input_tokens: tokens("input")
                    .saturating_add(tokens("cacheRead"))
                    .saturating_add(tokens("cacheWrite")),
                output_tokens: tokens("output"),
            }
        });
        Ok(usage
            .into_iter()
            .chain(spend(replies).map(AdapterOutput::Spend))
            .collect())
    }

    pub(super) fn agent_settled(&mut self) -> Outputs {
        if self.running().is_none() {
            return only(AdapterOutput::DuplicateIgnored);
        }
        let mut output = self.end_dropped_run()?;
        let turn = self.live_turn_any_phase()?;
        if turn.lifecycle.phase != TurnPhase::ModelEnded {
            return Err(AdapterError::EventSequence);
        }
        let outcome = turn
            .settlement_outcome
            .filter(|_| !turn.retry.failed)
            .unwrap_or(TurnState::Failed);
        output.extend(self.finish_turn(outcome)?);
        Ok(output)
    }

    pub(super) fn retry_start(&mut self, value: &Value) -> Outputs {
        let Some(attempt) = value.number("attempt").filter(|attempt| *attempt > 0) else {
            return only(AdapterOutput::Absorbed);
        };
        let turn = self.session_turn()?;
        if turn.retry.attempt.replace(attempt) == Some(attempt) {
            return only(AdapterOutput::DuplicateIgnored);
        }
        if turn.retry.notices >= RETRIES_SHOWN_PER_TURN {
            return only(AdapterOutput::Absorbed);
        }
        turn.retry.notices += 1;
        turn.retry.failed = false;
        turn.retry.final_error = None;
        turn.retry.waiting = Some(attempt);
        turn.settlement_message =
            failure_detail(value.get("errorMessage")).or_else(|| turn.settlement_message.take());
        let max_attempts = value
            .number("maxAttempts")
            .filter(|maximum| *maximum >= attempt);
        Ok(vec![
            AdapterOutput::AttemptFailed {
                attempt,
                max_attempts,
                message: turn.settlement_message.clone().unwrap_or_default(),
            },
            retry(attempt, max_attempts, SessionActivityState::Running),
        ])
    }

    pub(super) fn retry_end(&mut self, value: &Value) -> Outputs {
        let Some(success) = value.flag("success") else {
            return only(AdapterOutput::Absorbed);
        };
        let turn = self.session_turn()?;
        turn.retry.failed = !success;
        let state = if success {
            turn.settlement_message = None;
            turn.retry.attempt = None;
            turn.retry.final_error = None;
            SessionActivityState::Completed
        } else {
            turn.retry.final_error = failure_detail(value.get("finalError"));
            SessionActivityState::Cancelled
        };
        let waited = turn.retry.waiting.take();
        only(waited.map_or(AdapterOutput::Absorbed, |attempt| {
            retry(attempt, None, state)
        }))
    }

    pub(super) fn compaction_end(&mut self, value: &Value) -> Outputs {
        let turn = self.session_turn()?;
        let aborted = value.flag("aborted") == Some(true);
        let failed = value.get("errorMessage").is_some() || !value["result"].is_object();
        let mut output = Vec::new();
        if !std::mem::take(&mut turn.compaction_active) {
            if !aborted && !failed {
                return only(AdapterOutput::LateIgnored);
            }
            output.push(AdapterOutput::CompactionStarted);
        }
        if aborted {
            output.push(AdapterOutput::CompactionEnded(TurnState::Interrupted));
        } else if failed {
            output.push(AdapterOutput::CompactionEnded(TurnState::Failed));
            if turn.lifecycle.is_command() {
                let reason = value.get("errorMessage");
                output.push(super::notice(SessionNoticeLevel::Warning, "Pi", reason));
                turn.compaction_failure_shown = true;
            }
        } else {
            output.push(AdapterOutput::CompactionEnded(TurnState::Completed));
            output.extend(compaction_progress(value).map(AdapterOutput::Compacted));
        }
        Ok(output)
    }
}

pub(super) fn reply_outcome(reply: &Value) -> TurnState {
    match reply.text("stopReason") {
        Some("error") => TurnState::Failed,
        Some("aborted") => TurnState::Interrupted,
        _ => TurnState::Completed,
    }
}

fn spend(replies: &[&Value]) -> Option<TurnSpendReport> {
    let mut report = TurnSpendReport::default();
    let mut cost = None;
    let mut used = false;
    for reply in replies {
        for (kept, key) in [
            (&mut report.model_id, "model"),
            (&mut report.provider_id, "provider"),
        ] {
            if let Some(name) = reply.text(key) {
                *kept = Some(name.to_owned());
            }
        }
        let Some(usage) = reply.get("usage") else {
            continue;
        };
        used = true;
        for (total, key) in [
            (&mut report.input_tokens, "input"),
            (&mut report.output_tokens, "output"),
            (&mut report.cache_read_tokens, "cacheRead"),
            (&mut report.cache_write_tokens, "cacheWrite"),
        ] {
            *total = total.saturating_add(usage.number(key).unwrap_or(0));
        }
        let spent = usage.pointer("/cost/total").and_then(Value::as_f64);
        if let Some(spent) = spent.filter(|spent| spent.is_finite() && *spent >= 0.0) {
            cost = Some(cost.unwrap_or(0.0) + spent);
        }
    }
    (used && (cost.is_some() || report.model_id.is_some() || report.provider_id.is_some()))
        .then(|| report.with_cost_usd(cost).sanitized())
}

pub(super) fn failure_detail(value: Option<&Value>) -> Option<String> {
    failure_text(value?.as_str()?)
}

pub(in crate::translator) fn failure_text(detail: &str) -> Option<String> {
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

    let mut shown = String::new();
    let mut rest = detail.trim();
    while let Some(index) = pi_command_at(rest) {
        shown.push_str(&sage_acp_core::sanitize_diagnostic_text(&rest[..index]));
        shown.push_str(PI_SIGN_IN_COMMAND);
        rest = &rest[index + PI_SIGN_IN_COMMAND.len()..];
    }
    shown.push_str(&sage_acp_core::sanitize_diagnostic_text(rest));
    bound_detail(shown.trim())
}

const PI_SIGN_IN_COMMAND: &str = "/login";
const DETAIL_CHARS: usize = 512;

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
    let attempt = |key| value.number(key).unwrap_or(1);
    let reason = super::display_text(value.get("errorMessage"), 512)
        .map_or_else(String::new, |reason| format!(": {reason}"));
    let text = format!(
        "Pi is retrying a summary (attempt {} of {}){reason}",
        attempt("attempt"),
        attempt("maxAttempts"),
    );
    AdapterOutput::Notice {
        level: SessionNoticeLevel::Warning,
        source: "Pi",
        text,
        diagnostic: true,
    }
}

impl ActiveTurn {
    pub(in crate::translator) fn close_open_output(
        &mut self,
        outcome: TurnState,
    ) -> Vec<AdapterOutput> {
        let mut closed = Vec::new();
        if std::mem::take(&mut self.thought_active) {
            closed.push(AdapterOutput::ThoughtCompleted { outcome });
        }
        if std::mem::take(&mut self.reply_open) {
            closed.push(AdapterOutput::TextCompleted {
                external_id: None,
                outcome,
            });
        }
        if std::mem::take(&mut self.compaction_active) {
            closed.push(AdapterOutput::CompactionEnded(match outcome {
                TurnState::Failed => TurnState::Failed,
                _ => TurnState::Interrupted,
            }));
        }
        let waited = self.retry.waiting.take();
        closed.extend(waited.map(|attempt| retry(attempt, None, SessionActivityState::Cancelled)));
        closed
    }
}

fn compaction_progress(value: &Value) -> Option<String> {
    let result = &value["result"];
    let before = result.number("tokensBefore");
    let after = result
        .get("estimatedTokensAfter")
        .or_else(|| value.get("estimatedTokensAfter"))
        .and_then(Value::as_u64);
    let tokens = match (before, after) {
        (Some(before), Some(after)) => Some(format!("{before} \u{2192} ~{after} tokens")),
        (Some(before), None) => Some(format!("{before} tokens before")),
        (None, Some(after)) => Some(format!("~{after} tokens after")),
        (None, None) => None,
    };
    match (tokens, super::display_text(value.get("reason"), 64)) {
        (Some(tokens), Some(reason)) => Some(format!("{tokens} ({reason})")),
        (tokens, reason) => tokens.or(reason),
    }
}
