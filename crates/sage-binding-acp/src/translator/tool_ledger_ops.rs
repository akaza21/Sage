use sage_acp_core::{ToolInsertOutcome, ToolLookup};
use sage_acp_protocol::lifecycle::ToolState;

use super::StandardAcpTranslator;

impl StandardAcpTranslator {
    pub(super) fn sync_tool_pin(&mut self, id: &str) {
        let unsettled_diff = self
            .turn
            .diffs
            .values()
            .any(|record| record.tool_id == id && !record.settled);
        let asked = self.turn.permissions.values().any(|tool_id| tool_id == id);
        self.tools.set_pinned(id, unsettled_diff || asked);
    }

    pub(super) fn reported_state(
        &self,
        tool_id: &str,
        current: ToolState,
        reported: ToolState,
    ) -> ToolState {
        let open = matches!(
            current,
            ToolState::InProgress | ToolState::WaitingForApproval
        );
        if !open || reported != ToolState::Pending {
            reported
        } else if self.host_settled_tool(tool_id) {
            current
        } else {
            ToolState::WaitingForApproval
        }
    }

    pub(super) fn admit_tool_state(&mut self, id: &str, state: ToolState) -> bool {
        match self.tools.insert(id.to_owned(), state) {
            ToolInsertOutcome::Inserted => {}
            ToolInsertOutcome::Evicted { id: evicted, .. } => {
                self.turn.records.remove(&evicted);
            }
            ToolInsertOutcome::ActiveCapReached => return false,
        }
        self.tool_state_changed(id, state);
        true
    }

    pub(super) fn update_tool_state(&mut self, id: &str, next: ToolState) {
        if let ToolLookup::Present(slot) = self.tools.lookup_mut(id) {
            *slot = next;
        }
        self.tool_state_changed(id, next);
    }

    fn tool_state_changed(&mut self, id: &str, state: ToolState) {
        if state.is_terminal() {
            self.tools.mark_terminal(id);
        }
        self.sync_tool_pin(id);
    }
}
