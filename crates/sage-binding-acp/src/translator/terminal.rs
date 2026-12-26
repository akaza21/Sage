use serde_json::Value;

use sage_acp_core::{MessageFields, normalized_text};
#[cfg(any(test, feature = "test-support"))]
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::ItemLifecycle,
};

use super::decode::rpc_id;
use super::events::item_key;
use super::usage::{classify_usage_limit, extract_turn_spend};
use super::{
    AdapterEvent, MAX_EVENTS_PER_FRAME, StandardAcpTranslator, Translated, TranslationError,
};
use crate::surface::HARNESS_RPC_ERROR_CODE;

const MAX_TERMINAL_REQUESTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptTerminal {
    Completed,
    Cancelled,
    Failed,
}

impl PromptTerminal {
    #[cfg(any(test, feature = "test-support"))]
    pub fn turn_state(self) -> TurnState {
        match self {
            Self::Completed => TurnState::Completed,
            Self::Cancelled => TurnState::Cancelled,
            Self::Failed => TurnState::Failed,
        }
    }
}

impl StandardAcpTranslator {
    pub fn translate_prompt_result_value(&mut self, frame: Value) -> Translated {
        let request_id = rpc_id(frame.get("id"))?;
        let request = request_id.as_str();
        let result = frame.get("result");
        let stop_reason = result.and_then(|result| result.text("stopReason"));
        let terminal = prompt_terminal(frame.get("error").is_some(), stop_reason)?;
        let ended = match (&self.terminal, self.terminal_ledger.get(request)) {
            (_, Some(known)) => Some(*known == terminal),
            (Some((ended, known)), None) => Some(ended == request && *known == terminal),
            (None, None) => None,
        };
        match ended {
            Some(true) => return Ok(vec![AdapterEvent::IgnoredDuplicate]),
            Some(false) => return Err(TranslationError::TerminalConflict),
            None if self.pending_prompt.as_deref() != Some(request) => {
                return Err(TranslationError::ForeignId);
            }
            None => {}
        }
        let mut events = Vec::from_iter(self.turn_running());
        self.pending_prompt = None;
        self.record_terminal(request, terminal);
        let error = frame.object("error");
        events.extend(
            error
                .and_then(classify_usage_limit)
                .map(AdapterEvent::UsageLimit),
        );
        events.extend(
            result
                .and_then(extract_turn_spend)
                .map(AdapterEvent::TurnSpend),
        );
        if let Some(message) = error.and_then(|error| error.text("message")) {
            let data = error.and_then(|error| error.get("data"));
            let code = data.and_then(|data| data.text("errorKind"));
            events.push(failure(
                item_key(format!("error:{request}"))?,
                code.unwrap_or(HARNESS_RPC_ERROR_CODE),
                normalized_text("errorMessage", message)?,
            )?);
        } else if stop_reason == Some("refusal") {
            let message = format!("Declined by {}", self.profile.refusal_label);
            events.push(failure(
                item_key("harness-refusal")?,
                "harnessRefusal",
                SafeText::new("errorMessage", message)?,
            )?);
        }
        let delivered = frame.get("error").is_none() && terminal != PromptTerminal::Cancelled;
        let closed = self.turn.replies.close_all(delivered);
        events.extend(closed.into_iter().map(AdapterEvent::from));
        self.drain_diffs(
            terminal == PromptTerminal::Completed,
            MAX_EVENTS_PER_FRAME.saturating_sub(1),
            &mut events,
        )?;
        events.push(AdapterEvent::TurnTerminal(terminal));
        self.clear_turn_items();
        Ok(events)
    }

    pub fn reject_prompt(&mut self, request_id: &str) -> Result<(), TranslationError> {
        if self.pending_prompt.as_deref() != Some(request_id) || self.terminal.is_some() {
            return Err(TranslationError::ForeignId);
        }
        self.pending_prompt = None;
        self.clear_turn_items();
        Ok(())
    }

    fn record_terminal(&mut self, request_id: &str, terminal: PromptTerminal) {
        self.terminal = Some((request_id.to_owned(), terminal));
        if self.terminal_ledger.len() >= MAX_TERMINAL_REQUESTS
            && let Some(oldest) = self.terminal_ledger.keys().next().cloned()
        {
            self.terminal_ledger.remove(&oldest);
        }
        self.terminal_ledger.insert(request_id.to_owned(), terminal);
    }
}

fn prompt_terminal(
    failed: bool,
    stop_reason: Option<&str>,
) -> Result<PromptTerminal, TranslationError> {
    match stop_reason {
        _ if failed => Ok(PromptTerminal::Failed),
        None => Err(TranslationError::MalformedFrame),
        Some("end_turn") => Ok(PromptTerminal::Completed),
        Some("cancelled") => Ok(PromptTerminal::Cancelled),
        Some("refusal" | "max_tokens" | "max_turn_requests") => Ok(PromptTerminal::Failed),
        Some(_) => Err(TranslationError::UnknownTerminal),
    }
}

fn failure(
    external_key: ExternalId,
    code: &str,
    message: SafeText<8192>,
) -> Result<AdapterEvent, TranslationError> {
    let payload = NormalizedPayload::Error {
        kind: None,
        code: SafeText::new("errorCode", code)?,
        message,
        retryable: false,
        reason: None,
    };
    Ok(AdapterEvent::item(
        external_key,
        ItemLifecycle::Failed,
        payload,
    ))
}
