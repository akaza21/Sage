use sha2::{Digest, Sha256};

use sage_acp_core::{AdapterEvent, HarnessAdapter, PromptImage, ResourceMapper};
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

pub(crate) type SteeredItems = Vec<(ExternalId, NormalizedPayload)>;

pub fn steered_prompt_items(
    prompt: &sage_acp_core::Prompt,
    client_message_id: &RequiredText<512>,
) -> Result<SteeredItems, ContractError> {
    let digest = hex(&Sha256::digest(client_message_id.as_str().as_bytes()));
    let id = ExternalId::new("steeredMessageId", format!("sage-steer-{digest}"))?;
    let text = SafeText::new("steeredMessage", prompt.display_text())?;
    let mut items = vec![(id, NormalizedPayload::UserPrompt { text })];
    let images = prompt.images.0.iter();
    for (index, image) in images
        .filter_map(PromptImage::transcript_payload)
        .enumerate()
    {
        let id = ExternalId::new("steeredImageId", format!("sage-steer-{digest}-{index}"))?;
        items.push((id, image?));
    }
    Ok(items)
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

    pub(super) fn steered_facts(
        &mut self,
        event: &AdapterEvent,
        now_millis: i64,
        terminal: Option<TurnState>,
    ) -> Result<Vec<NormalizedFact>, AdapterPumpError> {
        let (request_id, lifecycle) = match event {
            AdapterEvent::SteerWaiting { request_id } => (*request_id, ItemLifecycle::Started),
            AdapterEvent::SteerResponse {
                request_id,
                accepted: true,
            } => (*request_id, ItemLifecycle::Completed),
            _ => return Ok(Vec::new()),
        };
        if terminal.is_some() {
            return Ok(Vec::new());
        }
        let waiting = (self.waiting_steers.iter()).position(|(id, _)| *id == request_id);
        let items = if let Some(index) = waiting {
            self.waiting_steers.swap_remove(index).1
        } else if self.pending_steer_request == Some(request_id) {
            self.pending_steer_items.take().unwrap_or_default()
        } else {
            return Ok(Vec::new());
        };
        if !lifecycle.is_terminal() {
            self.waiting_steers.push((request_id, items.clone()));
        }
        items
            .into_iter()
            .map(|(external_item_id, payload)| {
                let payload_bytes = payload_estimate_bytes(&payload)?;
                Ok(NormalizedFact::new(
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
                ))
            })
            .collect()
    }
}
