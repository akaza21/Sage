use sage_acp_core::{AdapterRuntimeError, EgressResolution};

use super::super::super::request::RequestKind;
use super::super::{CodexRuntime, support::map_adapter};

impl CodexRuntime {
    pub(super) fn resolve_request_egress(
        &mut self,
        request_id: u64,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let kind = self.inner.pending_kind(request_id);
        let unknown = resolution == EgressResolution::DeliveryUnknown;
        if kind == Some(RequestKind::McpListRefresh) && (unknown || resolution.is_unsent()) {
            self.inner.abandon_mcp_refresh();
            return Ok(());
        }
        if unknown {
            match kind {
                Some(RequestKind::GoalGet) => self.inner.goal_get_delivery_unknown(request_id),
                Some(RequestKind::GoalPause | RequestKind::GoalClear) => {
                    self.inner.goal_mutation_delivery_unknown(request_id)
                }
                _ => {}
            }
        }
        if resolution.is_unsent() {
            self.inner
                .reject_before_write(request_id)
                .map_err(map_adapter)?;
            if kind.is_some_and(RequestKind::starts_turn) {
                self.snapshots.clear();
            }
            if kind == Some(RequestKind::Models) {
                self.refresh_model_config();
            }
            if kind == Some(RequestKind::ThreadRevert) {
                self.inner.revert_unwritten();
            }
        }
        Ok(())
    }
}
