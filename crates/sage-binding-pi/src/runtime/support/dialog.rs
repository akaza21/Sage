use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressResolution, EgressToken, MessageFields,
    OrAdapterError, OutboundFrame,
};
use sage_acp_protocol::lifecycle::ItemLifecycle;
use sage_core::limits::LIMITS;
use serde_json::{Value, json};

use super::{
    super::{DenyStage, PiRuntime},
    Step,
    identity::unsupported_payload,
};
use crate::{AdapterError, AdapterOutput, decode::Record};

const DIALOG_NOTICES_PER_TURN: u8 = 8;

impl PiRuntime {
    pub(in crate::runtime) fn ingest_record(
        &mut self,
        record: Record,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let asks = matches!(&record, Record::Event { kind, value }
            if kind == "extension_ui_request"
                && matches!(value.text("method"), Some("confirm" | "select" | "input" | "editor")));
        if !asks {
            return self.translator.ingest_record(record);
        }
        if let Record::Event { value, .. } = &record
            && value.text("id").is_some_and(|id| self.dialog_cancelled(id))
        {
            return Ok(vec![AdapterOutput::DuplicateIgnored]);
        }
        self.ingest_question(record)
    }

    fn dialog_cancelled(&self, id: &str) -> bool {
        self.questions.settling.as_deref() == Some(id)
            || self.cancelled_dialogs.contains_key(id)
            || self
                .recent_cancelled_dialogs
                .iter()
                .any(|recent| recent == id)
    }

    pub(super) fn cancel_dialog(&mut self, id: String) -> Result<Step, AdapterRuntimeError> {
        let reply = self.cancel_dialog_reply(id)?;
        let event = match self.active_turn.as_mut() {
            None => AdapterEvent::IgnoredLate,
            Some(turn) if turn.dialog_notices >= DIALOG_NOTICES_PER_TURN => AdapterEvent::Absorbed,
            Some(turn) => {
                turn.dialog_notices += 1;
                let payload = unsupported_payload(
                    "pi_dialog_cancelled",
                    "Pi extension dialog was cancelled: this dialog is not supported",
                );
                let item_id = self.next_local_item("dialog")?;
                self.item(item_id, ItemLifecycle::Cancelled, None, payload)?
            }
        };
        Ok((Some(event), Some(reply)))
    }

    pub(super) fn cancel_dialog_reply(
        &mut self,
        id: String,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let frame = ui_response(&id, "cancelled", true).or_teardown()?;
        self.cancel_dialog_response(id, frame)
    }

    pub(super) fn cancel_dialog_response(
        &mut self,
        id: String,
        frame: OutboundFrame,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.cancelled_dialogs.len() >= LIMITS.queues.outstanding_rpc_per_session as usize {
            self.poison();
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let external = super::identity::external("piDialogId", id.clone())?;
        self.cancelled_dialogs.insert(id, DenyStage::Prepared);
        Ok(AdapterEgress::new(
            frame,
            EgressToken::permission_cancel(external),
        ))
    }

    pub(in crate::runtime) fn commit_dialog_cancel(
        &mut self,
        token: &EgressToken,
    ) -> Result<(), AdapterRuntimeError> {
        let id = token.cancelled_permission_request().or_egress_intent()?;
        self.cancelled_dialogs
            .get_mut(id)
            .or_egress_intent()?
            .commit();
        Ok(())
    }

    pub(in crate::runtime) fn resolve_dialog_cancel(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let id = token.cancelled_permission_request().or_egress_intent()?;
        if resolution.is_undelivered() {
            self.poison();
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let stage = self.cancelled_dialogs.get_mut(id).or_egress_intent()?;
        stage.resolve(resolution)?;
        if *stage == DenyStage::Written {
            self.cancelled_dialogs.remove(id);
            self.questions.settling.take_if(|settling| settling == id);
            self.remember_cancelled(id.to_owned());
        }
        Ok(())
    }

    pub(super) fn remember_cancelled(&mut self, id: String) {
        if self.recent_cancelled_dialogs.len() == LIMITS.queues.outstanding_rpc_per_session as usize
        {
            self.recent_cancelled_dialogs.pop_front();
        }
        self.recent_cancelled_dialogs.push_back(id);
    }
}

pub(crate) fn ui_response(
    id: &str,
    key: &str,
    value: impl Into<Value>,
) -> Result<OutboundFrame, AdapterRuntimeError> {
    let body = json!({"type": "extension_ui_response", "id": id, (key): value.into()});
    OutboundFrame::new(body.to_string().into_bytes()).or_frame()
}
