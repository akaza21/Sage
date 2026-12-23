use sage_acp_core::{ToolInsertOutcome, ToolLookup};
use sage_acp_protocol::lifecycle::ToolState;

use super::StandardAcpTranslator;

impl StandardAcpTranslator {
    pub(super) fn sync_tool_pin(&mut self, id: &str) {
        let has_unsettled_diff = self
            .diff_records
            .values()
            .any(|record| record.tool_id() == id && !record.settled());
        let has_active_permission = self.permissions.values().any(|tool_id| tool_id == id);
        self.tools
            .set_pinned(id, has_unsettled_diff || has_active_permission);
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
        } else if self.resolved_permissions.values().any(|id| id == tool_id) {
            current
        } else {
            ToolState::WaitingForApproval
        }
    }

    pub(super) fn admit_tool_state(&mut self, id: &str, state: ToolState) -> bool {
        match self.tools.insert(id.to_owned(), state) {
            ToolInsertOutcome::Inserted => {}
            ToolInsertOutcome::Evicted { id: evicted_id, .. } => {
                self.evict_tool_metadata(&evicted_id);
            }
            ToolInsertOutcome::ActiveCapReached => return false,
        }
        if state.is_terminal() {
            self.tools.mark_terminal(id);
        }
        self.sync_tool_pin(id);
        true
    }

    pub(super) fn update_tool_state(&mut self, id: &str, next: ToolState) {
        if let ToolLookup::Present(slot) = self.tools.lookup_mut(id) {
            *slot = next;
        }
        if next.is_terminal() {
            self.tools.mark_terminal(id);
        }
        self.sync_tool_pin(id);
    }

    fn evict_tool_metadata(&mut self, evicted_id: &str) {
        self.tool_categories.remove(evicted_id);
        self.tool_labels.remove(evicted_id);
        self.tool_inputs.remove(evicted_id);
        self.settled_reports.remove(evicted_id);
        if let Some(outcome) = self.command_outcomes.remove(evicted_id) {
            self.command_tail_bytes = self.command_tail_bytes.saturating_sub(outcome.tail_bytes());
            self.pending_write_bytes = self
                .pending_write_bytes
                .saturating_sub(outcome.pending_write_bytes());
        }
        self.store_command_snapshot(evicted_id, (None, Default::default()));
    }
}
