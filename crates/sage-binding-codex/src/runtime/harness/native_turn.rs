use sage_acp_core::adapter::{AdapterBatch, AdapterRuntimeError, HarnessTurnAuthority};
use sage_acp_protocol::{contract::RequiredText, lifecycle::TurnState};

use super::super::{CodexRuntime, IncomingEvent, IngressDisposition, support::map_adapter};

impl CodexRuntime {
    pub(super) fn adopt_native_turn(
        &mut self,
        client_message_id: RequiredText<512>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = self
            .inner
            .adopt_native_turn(client_message_id)
            .map_err(map_adapter)?;
        let running = IncomingEvent::Turn {
            id,
            state: TurnState::Running,
        };
        self.translate(IngressDisposition::Events(vec![running]), [0; 32])
    }

    pub(super) fn native_turn_authority(&self) -> Option<HarnessTurnAuthority> {
        self.inner
            .native_turn_access()
            .map(HarnessTurnAuthority::Access)
    }
}
