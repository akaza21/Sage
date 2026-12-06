use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::PiTranslator;
use crate::{
    decode::redact_structured_text,
    protocol::{AdapterError, AdapterOutput},
};
use sage_acp_core::redaction::text::{clip_display, neutralized};
use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload};

const INJECTED_USER_MESSAGES_PER_TURN: usize = 8;

const INJECTED_TEXT_BYTES: usize = 65_536;

impl PiTranslator {
    pub(crate) fn mark_injected_user_message(&mut self, digest: [u8; 32]) {
        let Ok(turn) = self.live_turn_any_phase() else {
            return;
        };
        if turn.injected_user_messages.len() >= INJECTED_USER_MESSAGES_PER_TURN {
            turn.injected_user_messages.pop_front();
        }
        turn.injected_user_messages.push_back(digest);
    }

    pub(in crate::translator) fn settle_injected(&mut self) {
        if let Some(turn) = self.active.as_mut() {
            turn.injected_user_messages.clear();
        }
    }

    pub(in crate::translator) fn claim_injected(&mut self, digest: [u8; 32]) -> Option<[u8; 32]> {
        let pending = &mut self.active.as_mut()?.injected_user_messages;
        let index = pending.iter().position(|marked| *marked == digest)?;
        pending.remove(index)
    }

    pub(in crate::translator) fn restore_injected(&mut self, digest: [u8; 32]) {
        if let Some(turn) = self.active.as_mut()
            && turn.injected_user_messages.len() < INJECTED_USER_MESSAGES_PER_TURN
        {
            turn.injected_user_messages.push_front(digest);
        }
    }

    pub(super) fn user_echo(
        &mut self,
        message: &Value,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let text = match &message["content"] {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return Ok(vec![AdapterOutput::Absorbed]),
        };
        let digest = injected_digest(&text);
        let pending = &mut self.live_turn_any_phase()?.injected_user_messages;
        let Some(index) = pending.iter().position(|marked| *marked == digest) else {
            return Ok(vec![AdapterOutput::Absorbed]);
        };
        pending.remove(index);
        let shown = clip_display(
            &redact_structured_text(&neutralized(&text, true)),
            INJECTED_TEXT_BYTES,
        );
        Ok(vec![AdapterOutput::Message(
            NormalizedPayload::UserPrompt {
                text: SafeText::new("injectedUserMessage", shown)
                    .map_err(|_| AdapterError::Malformed)?,
            },
        )])
    }
}

pub(in crate::translator) fn injected_digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}
