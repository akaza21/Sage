use sage_acp_protocol::{
    intent::ExternalId,
    lifecycle::{ItemLifecycle, TerminalUpdate, TurnState, classify_terminal},
};
use sage_core::limits::LIMITS;
use sha2::{Digest, Sha256};

use super::{
    AdapterError, ClientMessageId, CodexAdapter, ExternalKind, PlanEntries, RequestKind,
    ScopedExternalId, TurnBinding, push_bounded, turn_starts::StartState,
};

const OLDER_TURNS_MAX: usize = 1024;
const TERMINAL_ID_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TurnRecord {
    pub(super) id: ExternalId,
    pub(super) client_message_id: ClientMessageId,
    ended: Option<TurnState>,
    item_terminals: Vec<(String, ItemLifecycle)>,
    terminal_id_bytes: usize,
    unretried_error_fingerprints: Vec<[u8; 32]>,
    pub(super) user_stop: bool,
    plan: Option<PlanEntries>,
}

fn fingerprint(message: &str) -> [u8; 32] {
    Sha256::digest(message.as_bytes()).into()
}

impl CodexAdapter {
    pub fn bind_thread(&mut self, value: &str) -> Result<ScopedExternalId, AdapterError> {
        let id = ExternalId::new("externalSessionId", value.to_owned())?;
        if (self.external_thread_id.as_ref()).is_some_and(|current| *current != id) {
            return Err(AdapterError::IdentityConflict);
        }
        self.external_thread_id = Some(id.clone());
        Ok(self.scoped(ExternalKind::Session, id))
    }

    pub(crate) fn accept_thread_started(&mut self, value: &str) -> Result<(), AdapterError> {
        let opens = |kind| matches!(kind, RequestKind::Start | RequestKind::Resume);
        match self.pending.iter().filter(|(_, kind)| opens(*kind)).count() {
            0 => self.expect_thread(value),
            1 => self.bind_thread(value).map(drop),
            _ => Err(AdapterError::ForeignRequest),
        }
    }

    pub(super) fn thread(&self) -> Result<ExternalId, AdapterError> {
        (self.external_thread_id.clone()).ok_or(AdapterError::SessionUnavailable)
    }

    pub(crate) fn bound_thread_id(&self) -> Option<&str> {
        self.external_thread_id.as_ref().map(ExternalId::as_str)
    }

    pub(crate) fn expect_thread(&self, value: &str) -> Result<(), AdapterError> {
        if self.bound_thread_id() == Some(value) {
            Ok(())
        } else {
            Err(AdapterError::ForeignIdentity)
        }
    }

    fn turn(&self, turn: &str) -> Option<&TurnRecord> {
        (self.active_turn.iter().chain(&self.previous_turn))
            .find(|record| record.id.as_str() == turn)
    }

    fn turn_mut(&mut self, turn: &str) -> Result<&mut TurnRecord, AdapterError> {
        (self.active_turn.iter_mut().chain(&mut self.previous_turn))
            .find(|record| record.id.as_str() == turn)
            .ok_or(AdapterError::ForeignIdentity)
    }

    pub(super) fn begin_turn(
        &mut self,
        id: ExternalId,
        client_message_id: ClientMessageId,
    ) -> ScopedExternalId {
        self.active_turn = Some(TurnRecord {
            id: id.clone(),
            client_message_id: client_message_id.clone(),
            ended: None,
            item_terminals: Vec::new(),
            terminal_id_bytes: 0,
            unretried_error_fingerprints: Vec::new(),
            user_stop: false,
            plan: None,
        });
        self.scoped_to_turn(ExternalKind::Turn, id.clone(), id, client_message_id)
    }

    pub(crate) fn observe_turn_started(
        &mut self,
        value: &str,
    ) -> Result<(ScopedExternalId, TurnBinding), AdapterError> {
        let id = ExternalId::new("externalTurnId", value.to_owned())?;
        if let Some(provisional) = &self.provisional_turn {
            if self.turn_is_terminal(value) || provisional.started_id.is_some() {
                return Err(AdapterError::IdentityConflict);
            }
            if provisional.response_id == id {
                let client_message_id = provisional.client_message_id.clone();
                self.provisional_turn = None;
                let turn = self.begin_turn(id, client_message_id);
                return Ok((turn, TurnBinding::NewlyActive));
            }
            let turn = self.scoped(ExternalKind::Turn, id.clone());
            if let Some(provisional) = &mut self.provisional_turn {
                provisional.started_id = Some(id);
            }
            return Ok((turn, TurnBinding::Provisional));
        }
        if self.active_turn.is_some() {
            if !self.is_active_turn(value) {
                return Err(AdapterError::IdentityConflict);
            }
            return Ok((self.scoped_turn(value)?, TurnBinding::Active));
        }
        if self.turn_is_terminal(value) {
            return Ok((self.scoped_turn(value)?, TurnBinding::PreviousTerminal));
        }
        if !self.turn_starts.knows(&id) && self.joined_turn_overrides_access() {
            return Err(crate::incoming::IngressError::TurnAccessRefused.into());
        }
        let start = self.turn_starts.observe(&id)?;
        match start.state {
            StartState::Pending => {
                self.retire_action_handoff()?;
                let turn = self.begin_turn(id, start.client_message_id);
                Ok((turn, TurnBinding::NewlyActive))
            }
            StartState::Terminal(_) => {
                let client = start.client_message_id;
                let turn = self.scoped_to_turn(ExternalKind::Turn, id.clone(), id, client);
                Ok((turn, TurnBinding::PreviousTerminal))
            }
            StartState::Active(_) => Err(AdapterError::TurnIntentConflict),
        }
    }

    pub(crate) fn complete_turn_start(
        &mut self,
        request_id: u64,
        value: &str,
    ) -> Result<(ScopedExternalId, TurnBinding), AdapterError> {
        let id = ExternalId::new("externalTurnId", value.to_owned())?;
        let start = self.turn_starts.response(request_id, &id)?;
        if self.pending_kind(request_id) == Some(RequestKind::TurnStart)
            && let Some(result) = self.provision_response_turn(request_id, &id, &start)?
        {
            return Ok(result);
        }
        let client = start.client_message_id;
        let binding = match start.state {
            StartState::Pending => TurnBinding::NewlyActive,
            StartState::Active(_) => TurnBinding::Active,
            StartState::Terminal(_) => TurnBinding::PreviousTerminal,
        };
        let turn = if binding == TurnBinding::NewlyActive {
            if self.expect_turn(value).is_ok() {
                return Err(AdapterError::IdentityConflict);
            }
            self.begin_turn(id, client)
        } else {
            self.scoped_to_turn(ExternalKind::Turn, id.clone(), id, client)
        };
        self.finish_turn_start_response(request_id)?;
        Ok((turn, binding))
    }

    pub(crate) fn expect_turn(&self, value: &str) -> Result<(), AdapterError> {
        self.turn(value)
            .map(drop)
            .ok_or(AdapterError::ForeignIdentity)
    }

    pub(crate) fn has_pending_turn_start(&self) -> bool {
        self.turn_starts.has_pending()
    }

    pub(super) fn turn_in_progress(&self) -> bool {
        self.turn_starts.has_pending()
            || self.active_turn.is_some()
            || self.provisional_turn.is_some()
    }

    pub(crate) fn has_previous_turn(&self) -> bool {
        self.previous_turn.is_some()
    }

    pub(super) fn is_active_turn(&self, turn: &str) -> bool {
        self.turn(turn).is_some_and(|record| record.ended.is_none())
    }

    pub fn turn_is_terminal(&self, value: &str) -> bool {
        self.turn(value)
            .is_some_and(|record| record.ended.is_some())
    }

    pub(crate) fn turn_is_over(&self, value: &str) -> bool {
        self.older_turns.iter().any(|older| older.as_str() == value)
            || (self.provisional_turn.is_some() && self.turn_is_terminal(value))
    }

    pub(crate) fn stopped_by_user(&self, turn: &str) -> bool {
        self.turn(turn).is_some_and(|record| match record.ended {
            Some(state) => state == TurnState::Cancelled,
            None => record.user_stop,
        })
    }

    pub(crate) fn remember_turn_plan(&mut self, entries: PlanEntries) {
        if let Some(active) = &mut self.active_turn {
            active.plan = Some(entries);
        }
    }

    pub(crate) fn turn_plan(&self, turn: &str) -> Option<PlanEntries> {
        self.turn(turn)?.plan.clone()
    }

    pub(crate) fn remember_unretried_error(
        &mut self,
        turn: &str,
        message: &str,
    ) -> Result<(), AdapterError> {
        let known = &mut self.turn_mut(turn)?.unretried_error_fingerprints;
        let fingerprint = fingerprint(message);
        if !known.contains(&fingerprint) && known.len() < LIMITS.wire.items_per_turn as usize {
            known.push(fingerprint);
        }
        Ok(())
    }

    pub(crate) fn has_unretried_error(&self, turn: &str, message: &str) -> bool {
        self.turn(turn).is_some_and(|record| {
            (record.unretried_error_fingerprints).contains(&fingerprint(message))
        })
    }

    pub(crate) fn item_is_terminal(&self, turn: &str, id: &str) -> bool {
        self.turn(turn)
            .is_some_and(|record| record.item_terminals.iter().any(|(item, _)| item == id))
    }

    pub(crate) fn scoped_turn(&self, turn: &str) -> Result<ScopedExternalId, AdapterError> {
        self.scoped_in_turn(ExternalKind::Turn, turn, turn)
    }

    pub(crate) fn scoped_in_turn(
        &self,
        kind: ExternalKind,
        turn: &str,
        value: &str,
    ) -> Result<ScopedExternalId, AdapterError> {
        let record = self.turn(turn).ok_or(AdapterError::ForeignIdentity)?;
        let id = ExternalId::new("externalId", value.to_owned())?;
        let client = record.client_message_id.clone();
        Ok(self.scoped_to_turn(kind, id, record.id.clone(), client))
    }

    fn scoped_to_turn(
        &self,
        kind: ExternalKind,
        id: ExternalId,
        turn: ExternalId,
        client_message_id: ClientMessageId,
    ) -> ScopedExternalId {
        ScopedExternalId {
            turn_id: Some(turn),
            turn_client_message_id: Some(client_message_id),
            ..self.scoped(kind, id)
        }
    }

    pub(crate) fn accept_turn_terminal(
        &mut self,
        id: &str,
        state: TurnState,
    ) -> Result<TerminalUpdate, AdapterError> {
        let record = self.turn(id).ok_or(AdapterError::ForeignIdentity)?;
        let update = classify_terminal(record.ended.as_ref(), &state);
        if update == TerminalUpdate::Apply
            && let Some(mut turn) = self.active_turn.take()
        {
            self.turn_starts.mark_terminal(&turn.id);
            turn.ended = Some(state);
            if let Some(older) = self.previous_turn.replace(turn) {
                push_bounded(&mut self.older_turns, OLDER_TURNS_MAX, older.id);
            }
            self.deferred_interrupt = false;
        }
        Ok(update)
    }

    pub(crate) fn accept_item_terminal(
        &mut self,
        turn: &str,
        id: &str,
        state: ItemLifecycle,
    ) -> Result<TerminalUpdate, AdapterError> {
        let record = self.turn_mut(turn)?;
        if let Some((_, known)) = record.item_terminals.iter().find(|(item, _)| item == id) {
            return Ok(classify_terminal(Some(known), &state));
        }
        if record.ended.is_some() {
            return Err(AdapterError::ForeignIdentity);
        }
        if record.item_terminals.len() >= LIMITS.wire.items_per_turn as usize
            || record.terminal_id_bytes + id.len() > TERMINAL_ID_BYTES
        {
            return Err(AdapterError::TerminalLedgerFull);
        }
        record.terminal_id_bytes += id.len();
        record.item_terminals.push((id.to_owned(), state));
        Ok(TerminalUpdate::Apply)
    }
}
