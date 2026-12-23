use sage_acp_protocol::{
    access_mode::SessionAccessMode, contract::RequiredText, intent::ExternalId,
};

use sage_acp_core::Prompt;
use sage_acp_core::REVIEW_ACCESS_REFUSED;
use sage_acp_core::SessionAction;

use super::super::{AdapterError, CodexAdapter, ExternalKind, RequestKind, ScopedExternalId};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeTurn {
    announced: Option<ExternalId>,
    thread_access: SessionAccessMode,
    pending_access: Option<(u64, SessionAccessMode)>,
    thread_plans: bool,
}

impl Default for NativeTurn {
    fn default() -> Self {
        Self {
            announced: None,
            thread_access: SessionAccessMode::ReadOnly,
            pending_access: None,
            thread_plans: false,
        }
    }
}

impl CodexAdapter {
    pub(crate) fn announce_native_turn(
        &mut self,
        turn: &str,
    ) -> Result<Option<ScopedExternalId>, AdapterError> {
        let id = ExternalId::new("externalTurnId", turn.to_owned())?;
        if self.active_turn_id.is_some()
            || self.provisional_turn.is_some()
            || self.action_handoff.is_some()
            || self.turn_start_correlations.has_pending()
            || self.turn_start_correlations.knows(&id)
            || self
                .previous_turn
                .as_ref()
                .is_some_and(|previous| previous.id == id)
        {
            return Ok(None);
        }
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        if self.native_turn.announced.replace(id).is_some() {
            return Err(AdapterError::IdentityConflict);
        }
        Ok(Some(self.scoped(ExternalKind::Session, thread)))
    }

    pub(crate) fn has_announced_native_turn(&self) -> bool {
        self.native_turn.announced.is_some()
    }

    pub(crate) fn native_turn_access(&self) -> Option<SessionAccessMode> {
        self.native_turn
            .announced
            .as_ref()
            .map(|_| self.native_turn.thread_access)
    }

    pub(in crate::state) fn thread_plans(&self) -> bool {
        self.native_turn.thread_plans
    }

    pub(crate) fn adopt_thread_plans(&mut self, plans: bool) {
        self.native_turn.thread_plans = plans;
    }

    pub(in crate::state) fn ask_thread_access(
        &mut self,
        request_id: u64,
        access: SessionAccessMode,
    ) {
        self.native_turn.pending_access = Some((request_id, access));
    }

    pub(crate) fn turn_access(&self) -> SessionAccessMode {
        (self.native_turn.pending_access).map_or(self.native_turn.thread_access, |(_, asked)| asked)
    }

    pub(crate) fn take_refused_edits(&mut self) -> bool {
        self.refuses_edits
            && self.turn_access() == SessionAccessMode::WorkspaceWrite
            && !std::mem::replace(&mut self.said_edits_are_refused, true)
    }

    pub(in crate::state) fn joined_turn_overrides_access(&self) -> bool {
        self.native_turn
            .pending_access
            .is_some_and(|(request_id, asked)| {
                self.pending_kind(request_id).is_some()
                    && self.turn_start_correlations.is_pending(request_id)
                    && self.thread_access_overrides(asked)
            })
    }

    fn thread_access_overrides(&self, asked: SessionAccessMode) -> bool {
        self.native_turn.thread_access != SessionAccessMode::ReadOnly
            && self.native_turn.thread_access != asked
    }

    pub fn prompt_refusal(
        &self,
        prompt: &Prompt,
        access: SessionAccessMode,
    ) -> Option<&'static str> {
        (matches!(prompt.action, Some(SessionAction::Review { .. }))
            && self.thread_access_overrides(access))
        .then_some(REVIEW_ACCESS_REFUSED)
    }

    pub(crate) fn accept_thread_access(&mut self, request_id: u64) {
        if let Some((pending, access)) = self.native_turn.pending_access
            && pending == request_id
        {
            if self.pending_kind(request_id) == Some(RequestKind::TurnStart) {
                self.native_turn.thread_plans = access == SessionAccessMode::Plan;
                self.native_turn.thread_access = match access {
                    SessionAccessMode::Plan => SessionAccessMode::ReadOnly,
                    access => access,
                };
            }
            self.native_turn.pending_access = None;
        }
    }

    pub(crate) fn adopt_native_turn(
        &mut self,
        client_message_id: RequiredText<512>,
    ) -> Result<ScopedExternalId, AdapterError> {
        let id = self
            .native_turn
            .announced
            .take()
            .ok_or(AdapterError::TurnIntentConflict)?;
        if self.active_turn_id.is_some() || self.provisional_turn.is_some() {
            return Err(AdapterError::TurnIntentConflict);
        }
        self.active_turn_client_message_id = Some(client_message_id);
        self.active_item_terminals.clear();
        self.active_unretried_error_fingerprints.clear();
        self.active_terminal_id_bytes = 0;
        self.active_turn_id = Some(id.clone());
        self.scoped_turn(id.as_str())
    }
}
