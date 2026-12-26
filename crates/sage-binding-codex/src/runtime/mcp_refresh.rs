use super::super::state::{McpListAnswer, ScopedExternalId};
use super::{CodexRuntime, identity};
use sage_acp_core::{AdapterEgress, AdapterEvent, AdapterRuntimeError};

impl CodexRuntime {
    pub(super) fn accept_oversized_mcp_response(&mut self, id: u64) -> bool {
        let Some(answer) = self.inner.take_mcp_list_answer(id) else {
            return false;
        };
        match answer {
            McpListAnswer::Awaited => {
                self.native_rpc_reply = Some(sage_acp_core::NativeRpcReply::TooLarge);
            }
            McpListAnswer::RefreshAwaited => {
                self.inner.complete_mcp_refresh(false);
            }
            McpListAnswer::Abandoned => {}
        }
        true
    }

    pub(super) fn session_opened(
        &mut self,
        id: ScopedExternalId,
        loaded: bool,
    ) -> Result<(AdapterEvent, Option<AdapterEgress>), AdapterRuntimeError> {
        let ready = AdapterEvent::SessionReady {
            id: identity(id),
            loaded,
        };
        Ok((ready, self.queued_mcp_refresh()?))
    }

    pub(super) fn finish_mcp_refresh(
        &mut self,
        updated: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.complete_mcp_refresh(updated);
        self.queued_mcp_refresh()
    }

    fn queued_mcp_refresh(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.inner.has_queued_mcp_refresh() {
            self.start_or_queue_mcp_refresh()
        } else {
            Ok(None)
        }
    }

    pub(super) fn start_or_queue_mcp_refresh(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let started = (self.inner.can_start_mcp_refresh())
            .then(|| self.next_id().ok())
            .flatten()
            .and_then(|id| Some((id, self.inner.start_mcp_refresh(id).ok()?)));
        let Some((id, request)) = started else {
            self.inner.queue_mcp_refresh();
            return Ok(None);
        };
        self.continuation(id, request.bytes).map(Some)
    }
}
