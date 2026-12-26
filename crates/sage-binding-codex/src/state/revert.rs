use super::{AdapterError, CodexAdapter, RequestKind};
use serde_json::{Value, json};

use crate::request::OutgoingRequest;
use sage_acp_core::{MessageFields, NativeRpcReply};
use sage_acp_protocol::contract::SafeText;
use sage_core::text::truncate_utf8;

impl CodexAdapter {
    pub fn revert(
        &mut self,
        id: u64,
        client_message_id: &str,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.admit_revert()?;
        let turn = (self.previous_turn.as_ref())
            .filter(|turn| turn.client_message_id.as_str() == client_message_id)
            .map(|turn| turn.id.as_str().to_owned())
            .filter(|turn| self.reverted_turn.as_ref() != Some(turn))
            .filter(|turn| !turn.starts_with(super::REJECTED_TURN))
            .ok_or(AdapterError::ForeignRequest)?;
        let request = self.revert_before(id, &turn)?;
        self.revert_target = Some(turn);
        Ok(request)
    }

    pub fn rewind_at(
        &mut self,
        id: u64,
        native_turn: &str,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.admit_revert()?;
        if native_turn.starts_with(super::REJECTED_TURN) {
            return Err(AdapterError::ForeignRequest);
        }
        let request = self.revert_before(id, native_turn)?;
        self.revert_target = self
            .previous_turn
            .as_ref()
            .map(|turn| turn.id.as_str().to_owned());
        Ok(request)
    }

    fn admit_revert(&self) -> Result<(), AdapterError> {
        if self.revert_pending() || self.pending_fork.is_some() || self.turn_in_progress() {
            return Err(AdapterError::TurnAlreadyActive);
        }
        Ok(())
    }

    fn revert_before(
        &mut self,
        id: u64,
        native_turn: &str,
    ) -> Result<OutgoingRequest, AdapterError> {
        let thread = self.thread()?;
        let params = json!({"beforeTurnId": native_turn});
        self.reserve(OutgoingRequest::on_thread(
            id,
            RequestKind::ThreadRevert,
            &thread,
            params,
        )?)
    }

    pub fn reverted(&self, client_message_id: &str) -> bool {
        self.previous_turn.as_ref().is_some_and(|turn| {
            turn.client_message_id.as_str() == client_message_id
                && self.reverted_turn.as_deref() == Some(turn.id.as_str())
        })
    }

    pub(crate) fn revert_pending(&self) -> bool {
        self.awaits(RequestKind::ThreadRevert)
    }

    pub(crate) fn revert_unwritten(&mut self) {
        self.revert_target = None;
    }

    pub(crate) fn complete_revert(&mut self, id: u64, error: Option<&Value>) -> NativeRpcReply {
        self.take_pending(id);
        let target = self.revert_target.take();
        let Some(error) = error else {
            self.reverted_turn = target;
            return NativeRpcReply::Controlled(None);
        };
        let mut reason = error
            .text("message")
            .unwrap_or("Codex could not undo the turn.")
            .to_owned();
        truncate_utf8(&mut reason, 512);
        NativeRpcReply::ControlRefused(SafeText::new("controlSummary", reason).ok())
    }
}
