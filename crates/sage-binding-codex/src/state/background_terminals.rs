use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::OutgoingRequest;
use sage_acp_core::{MAX_BACKGROUND_TERMINALS, TerminalAction};
use serde_json::json;

fn is_list(kind: RequestKind) -> bool {
    kind == RequestKind::TerminalsList
}

impl CodexAdapter {
    pub fn background_terminals(
        &mut self,
        id: u64,
        action: &TerminalAction,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.native_background_terminals)?;
        let held = matches!(action, TerminalAction::List) && self.abandoned_too_many(is_list);
        if self.terminals_pending() || held {
            return Err(AdapterError::TurnIntentConflict);
        }
        let thread = self.thread()?;
        let (kind, params) = match action {
            TerminalAction::List => (
                RequestKind::TerminalsList,
                json!({"limit": MAX_BACKGROUND_TERMINALS}),
            ),
            TerminalAction::Stop(handle) => {
                (RequestKind::TerminalsStop, json!({"processId": handle}))
            }
            TerminalAction::StopAll => (RequestKind::TerminalsStopAll, json!({})),
        };
        self.reserve(OutgoingRequest::on_thread(id, kind, &thread, params)?)
    }

    pub(crate) fn terminals_pending(&self) -> bool {
        self.pending_id(RequestKind::is_terminals).is_some()
    }

    pub(crate) fn abandon_terminals_list(&mut self) {
        self.abandon(is_list);
    }
}
