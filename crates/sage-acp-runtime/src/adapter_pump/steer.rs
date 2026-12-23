use sha2::{Digest, Sha256};

use sage_acp_core::{AdapterEvent, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{
    contract::{ContractError, RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
};

use super::{
    AdapterPump,
    batch_journal::AdapterBatchJournal,
    coalescer::NormalizedFact,
    error::AdapterPumpError,
    events::DurableAdapterEvent,
    payload::{hex, payload_estimate_bytes},
};

pub fn steered_prompt_item(
    prompt: &sage_acp_core::Prompt,
    client_message_id: &RequiredText<512>,
) -> Result<(ExternalId, NormalizedPayload), ContractError> {
    let digest = Sha256::digest(client_message_id.as_str().as_bytes());
    let id = ExternalId::new("steeredMessageId", format!("sage-steer-{}", hex(&digest)))?;
    let text = SafeText::new("steeredMessage", prompt.display_text())?;
    Ok((id, NormalizedPayload::UserPrompt { text }))
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) fn note_steer_response(&mut self, event: &AdapterEvent) {
        let (request_id, accepted) = match event {
            AdapterEvent::SteerWaiting { request_id } => (request_id, true),
            AdapterEvent::SteerResponse {
                request_id,
                accepted,
            } => (request_id, *accepted),
            _ => return,
        };
        if self.pending_steer_request == Some(*request_id) {
            self.steer_response = Some(accepted);
        }
    }

    pub(super) fn steered_item(
        &mut self,
        request_id: u64,
        lifecycle: ItemLifecycle,
        now_millis: i64,
        terminal: Option<TurnState>,
    ) -> Result<Option<NormalizedFact>, AdapterPumpError> {
        if terminal.is_some() {
            return Ok(None);
        }
        let waiting = self
            .waiting_steers
            .iter()
            .position(|(id, _)| *id == request_id);
        let item = if let Some(index) = waiting {
            Some(self.waiting_steers.swap_remove(index).1)
        } else if self.pending_steer_request == Some(request_id) {
            self.pending_steer_item.take().map(|item| *item)
        } else {
            None
        };
        let Some((external_item_id, payload)) = item else {
            return Ok(None);
        };
        if !lifecycle.is_terminal() {
            self.waiting_steers
                .push((request_id, (external_item_id.clone(), payload.clone())));
        }
        let payload_bytes = payload_estimate_bytes(&payload)?;
        Ok(Some(NormalizedFact::new(
            DurableAdapterEvent::Item {
                scope: self.scope(),
                external_item_id,
                lifecycle,
                tool_state: None,
                payload,
                payload_digest: String::new(),
                encoded_payload: None,
                now_millis,
            },
            payload_bytes,
        )))
    }
}
