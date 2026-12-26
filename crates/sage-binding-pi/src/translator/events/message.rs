use serde_json::{Value, json};

use super::{
    super::PiTranslator,
    Outputs, assistant_message, clean, message_id, only,
    turn::{failure_detail, reply_outcome},
};
use crate::{
    decode::{ITEM_BYTES, bounded_text, first_field},
    protocol::{AdapterError, AdapterOutput},
};
use sage_acp_core::MessageFields;
use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload, lifecycle::TurnState};

const EXTENSION_MESSAGES_PER_TURN: u8 = 64;

fn extension_message(label: &str, text: &str, details: Option<&Value>) -> Outputs {
    let label = SafeText::new("extensionLabel", clean(label, 128));
    let text = SafeText::new("extensionText", clean(text, 16384));
    let details = details
        .map(|details| SafeText::new("extensionDetails", clean(&details.to_string(), 16384)))
        .transpose();
    let (Ok(label), Ok(text), Ok(details)) = (label, text, details) else {
        return Err(AdapterError::Malformed);
    };
    only(AdapterOutput::Message(
        NormalizedPayload::ExtensionMessage {
            label,
            text,
            details,
        },
    ))
}

impl PiTranslator {
    pub(super) fn message_end(&mut self, value: &Value) -> Outputs {
        let message = &value["message"];
        if !assistant_message(value) {
            return self.other_message(message);
        }
        let outcome = reply_outcome(message);
        let turn = self.live_turn()?;
        turn.reply_open = false;
        turn.last_reply = Some(Box::new(json!({
            "role": "assistant",
            "stopReason": message.get("stopReason"),
            "errorMessage": message.get("errorMessage"),
            "usage": message.get("usage"),
        })));
        turn.settlement_message = (outcome == TurnState::Failed)
            .then(|| failure_detail(message.get("errorMessage")))
            .flatten();
        let thought = self.complete_thought(outcome);
        let external_id = message_id(value)?;
        let text = AdapterOutput::TextCompleted {
            external_id,
            outcome,
        };
        Ok(thought.into_iter().chain([text]).collect())
    }

    fn other_message(&mut self, message: &Value) -> Outputs {
        match message["role"].as_str().unwrap_or("") {
            "toolResult" | "system" | "bashExecution" | "branchSummary" | "compactionSummary" => {
                return only(AdapterOutput::Absorbed);
            }
            "user" => return self.user_echo(message),
            "custom" => {}
            _ => return self.unknown_event("message_role"),
        }
        match message["display"].as_bool() {
            Some(false) => return only(AdapterOutput::Absorbed),
            Some(true) => {}
            None => return self.unknown_event("custom_message_without_display"),
        }
        let Some(label) = message["customType"].as_str() else {
            return self.unknown_event("custom_message_without_type");
        };
        let turn = self.live_turn_any_phase()?;
        if turn.extension_messages > EXTENSION_MESSAGES_PER_TURN {
            return only(AdapterOutput::Absorbed);
        }
        turn.extension_messages += 1;
        if turn.extension_messages > EXTENSION_MESSAGES_PER_TURN {
            return extension_message(
                "Extension messages",
                "Further extension messages in this turn are hidden.",
                None,
            );
        }
        let content = &message["content"];
        let parts = content.as_array().map(Vec::as_slice).unwrap_or_default();
        let shown: Vec<&str> = parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect();
        let unsupported =
            !content.is_string() && (!content.is_array() || shown.len() < parts.len());
        let text = content
            .as_str()
            .map_or_else(|| shown.concat(), str::to_owned);
        let mut output = extension_message(label, &text, message.get("details"))?;
        if unsupported {
            output.extend(self.unknown_event("message_content")?);
        }
        Ok(output)
    }

    pub(super) fn message_update(&mut self, value: &Value) -> Outputs {
        let names = ["assistantMessageEvent", "assistant_message_event"];
        let event = first_field(value, &names).unwrap_or(&Value::Null);
        let kind = event.text("type").unwrap_or_default();
        if matches!(
            kind,
            "start"
                | "done"
                | "error"
                | "text_start"
                | "text_end"
                | "toolcall_start"
                | "toolcall_delta"
                | "toolcall_end"
        ) {
            return only(AdapterOutput::Absorbed);
        }
        let turn = self.live_turn()?;
        if kind == "thinking_start" {
            turn.thought_active = true;
            return only(AdapterOutput::ThoughtStarted);
        }
        if kind == "thinking_end" {
            return Ok(self
                .complete_thought(TurnState::Completed)
                .into_iter()
                .collect());
        }
        let Some(text) = bounded_text(event.get("delta"), ITEM_BYTES)? else {
            return self.unknown_event("message_update_without_text_delta");
        };
        match kind {
            "thinking_delta" => {
                self.live_turn()?.thought_active = true;
                only(AdapterOutput::ThoughtDelta { text })
            }
            "text_delta" => only(AdapterOutput::TextDelta { text }),
            _ => self.unknown_event("message_update_non_text_delta"),
        }
    }
}
