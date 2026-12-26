use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::OutgoingRequest;
use sage_acp_core::TerminalAction;

fn is_list(kind: RequestKind) -> bool {
    kind == RequestKind::TerminalsList
}

impl CodexAdapter {
    pub fn background_terminals(
        &mut self,
        id: u64,
        action: &TerminalAction,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.snapshot.native_background_terminals)?;
        let held = matches!(action, TerminalAction::List) && self.abandoned_too_many(is_list);
        if self.terminals_pending() || held {
            return Err(AdapterError::TurnIntentConflict);
        }
        let thread = self.thread()?;
        self.reserve(OutgoingRequest::background_terminals(id, &thread, action)?)
    }

    pub(crate) fn terminals_pending(&self) -> bool {
        self.pending_id(RequestKind::is_terminals).is_some()
    }

    pub(crate) fn abandon_terminals_list(&mut self) {
        self.abandon(is_list);
    }
}
