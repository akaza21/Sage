use sage_acp_core::Prompt;
use sage_acp_protocol::{access_mode::SessionAccessMode, contract::SageTurnId};
use sage_acp_store::SendObservation;

use super::super::{WriteFence, WriteFenceError};

pub(super) struct PromptDelivery {
    fence: WriteFence,
    prompt: Option<(Prompt, SessionAccessMode)>,
}

impl PromptDelivery {
    pub(super) fn new(turn_id: SageTurnId, prompt: Prompt, access_mode: SessionAccessMode) -> Self {
        Self {
            fence: WriteFence::bound(turn_id),
            prompt: Some((prompt, access_mode)),
        }
    }

    pub(super) fn delivered(turn_id: SageTurnId) -> Self {
        Self {
            fence: WriteFence::delivered(turn_id),
            prompt: None,
        }
    }

    pub(super) fn begin_write(
        &mut self,
        turn_id: &SageTurnId,
    ) -> Result<(Prompt, SessionAccessMode), WriteFenceError> {
        self.fence.begin_write(turn_id)?;
        self.prompt.clone().ok_or(WriteFenceError::State)
    }

    pub(super) fn accept_observation(
        &mut self,
        turn_id: &SageTurnId,
        observation: SendObservation,
    ) -> Result<(), WriteFenceError> {
        self.fence.accept_observation(turn_id, observation)?;
        if self.fence.delivery_settled() {
            self.prompt = None;
        }
        Ok(())
    }

    pub(super) fn fence(&self) -> &WriteFence {
        &self.fence
    }
}
