use sha2::{Digest, Sha256};

use sage_acp_core::adapter::{HarnessAdapter, ResourceMapper};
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
    prompt: &sage_acp_core::prompt::Prompt,
    client_message_id: &RequiredText<512>,
) -> Result<(ExternalId, NormalizedPayload), ContractError> {
    let digest = Sha256::digest(client_message_id.as_str().as_bytes());
    let id = ExternalId::new("steeredMessageId", format!("sage-steer-{}", hex(&digest)))?;
    let text = SafeText::new("steeredMessage", prompt.display_text())?;
    Ok((id, NormalizedPayload::UserPrompt { text }))
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) fn steered_item(
        &mut self,
        request_id: u64,
        now_millis: i64,
        terminal: Option<TurnState>,
    ) -> Result<Option<NormalizedFact>, AdapterPumpError> {
        if terminal.is_some() || self.pending_steer_request != Some(request_id) {
            return Ok(None);
        }
        let Some(item) = self.pending_steer_item.take() else {
            return Ok(None);
        };
        let (external_item_id, payload) = *item;
        let payload_bytes = payload_estimate_bytes(&payload)?;
        Ok(Some(NormalizedFact::new(
            DurableAdapterEvent::Item {
                scope: self.scope(),
                external_item_id,
                lifecycle: ItemLifecycle::Completed,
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
