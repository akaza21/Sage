use super::super::state::ScopedExternalId;
use super::{CodexRuntime, identity};
use crate::acp::bindings::adapter::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken,
};
use crate::acp::transport::OutboundFrame;
use sage_acp_protocol::contract::RequiredText;

impl CodexRuntime {
    pub(super) fn accept_oversized_mcp_response(&mut self, id: u64) -> bool {
        let Some(answer) = self.inner.take_mcp_list_answer(id) else {
            return false;
        };
        match answer {
            super::super::state::McpListAnswer::Awaited => {
                self.native_rpc_reply = Some(crate::acp::goal::NativeRpcReply::TooLarge);
            }
            super::super::state::McpListAnswer::RefreshAwaited => {
                self.inner.complete_mcp_refresh(false);
            }
            super::super::state::McpListAnswer::Abandoned
            | super::super::state::McpListAnswer::RefreshAbandoned => {}
        }
        true
    }

    pub(super) fn session_ready_event(
        &mut self,
        id: ScopedExternalId,
        current_model: Option<RequiredText<512>>,
        current_effort: Option<RequiredText<512>>,
    ) -> AdapterEvent {
        self.snapshots.clear();
        self.adopt_ready_settings(current_model, current_effort);
        AdapterEvent::SessionReady {
            id: identity(id),
            loaded: false,
        }
    }

    pub(super) fn session_loaded_event(&mut self, id: ScopedExternalId) -> AdapterEvent {
        self.snapshots.clear();
        AdapterEvent::SessionReady {
            id: identity(id),
            loaded: true,
        }
    }

    pub(super) fn trigger_mcp_refresh_egress(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.emit_or_queue_mcp_refresh_egress()
    }

    pub(super) fn finish_mcp_refresh_egress(
        &mut self,
        updated: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.complete_mcp_refresh(updated);
        self.queued_mcp_refresh_egress()
    }

    pub(super) fn queued_mcp_refresh_egress(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.inner.has_queued_mcp_refresh() {
            self.emit_or_queue_mcp_refresh_egress()
        } else {
            Ok(None)
        }
    }

    fn emit_or_queue_mcp_refresh_egress(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if !self.inner.can_start_mcp_refresh() {
            self.inner.queue_mcp_refresh();
            return Ok(None);
        }
        let Ok(id) = self.next_id() else {
            self.inner.queue_mcp_refresh();
            return Ok(None);
        };
        match self.inner.start_mcp_refresh(id) {
            Ok(request) => {
                let frame =
                    OutboundFrame::new(request.bytes).map_err(|_| AdapterRuntimeError::Frame)?;
                Ok(Some(AdapterEgress::new(
                    frame,
                    EgressToken::native_rpc_continuation(id),
                )))
            }
            Err(_) => {
                self.inner.queue_mcp_refresh();
                Ok(None)
            }
        }
    }
}
