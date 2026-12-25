use sage_acp_core::{AdapterBatch, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::intent::session_event::PendingSessionEvents;
use sage_core::limits::LIMITS;

use super::ActivatedSession;

pub struct IdleActivationParts<A, J, R> {
    pub(crate) adapter: A,
    pub(super) journal: J,
    pub(crate) resources: R,
    pub(crate) session: ActivatedSession,
    pending_session_events: PendingSessionEvents,
    turn_started: bool,
}

pub struct RecoveryActivationParts<A, J, R> {
    pub adapter: A,
    pub journal: J,
    pub resources: R,
}

impl<A, J, R> RecoveryActivationParts<A, J, R> {
    pub fn into_parts(self) -> (A, J, R) {
        (self.adapter, self.journal, self.resources)
    }
}

pub struct TeardownActivationParts<A, J, R> {
    pub adapter: A,
    pub journal: J,
    pub resources: R,
}

impl<A, J, R> TeardownActivationParts<A, J, R> {
    pub fn into_parts(self) -> (A, J, R) {
        (self.adapter, self.journal, self.resources)
    }
}

impl<A, J, R> IdleActivationParts<A, J, R> {
    pub fn new(adapter: A, journal: J, resources: R, session: ActivatedSession) -> Self {
        Self {
            adapter,
            journal,
            resources,
            session,
            pending_session_events: PendingSessionEvents::default(),
            turn_started: false,
        }
    }

    pub(crate) fn with_pending_session_events(mut self, events: PendingSessionEvents) -> Self {
        self.pending_session_events = events;
        self
    }

    pub(crate) fn take_pending_session_events(&mut self) -> PendingSessionEvents {
        std::mem::take(&mut self.pending_session_events)
    }

    pub fn session(&self) -> &ActivatedSession {
        &self.session
    }

    pub fn into_parts(self) -> (A, J, R, ActivatedSession) {
        (self.adapter, self.journal, self.resources, self.session)
    }

    pub fn journal(&self) -> &J {
        &self.journal
    }
}

impl<A: HarnessAdapter, J, R: ResourceMapper> IdleActivationParts<A, J, R> {
    pub fn turn_started(&self) -> bool {
        self.turn_started
    }
    pub fn decline_started_turn(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<(), crate::AdapterPumpError> {
        let egress = self.adapter.decline_turn()?;
        self.turn_started = false;
        crate::adapter_pump::write_idle_egress(&mut self.adapter, egress, transport)
    }
    pub fn accept_idle_batch(
        &mut self,
        batch: AdapterBatch,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<(), crate::AdapterPumpError> {
        use crate::AdapterPumpError;
        use sage_acp_core::{AdapterEvent, EgressResolution, FrameFailure, FrameFailureKind};
        let (events, egress) = batch.into_parts();
        let mut catalog = None;
        for event in events {
            match event {
                AdapterEvent::Models {
                    models,
                    next_cursor,
                } if catalog.is_none() => {
                    catalog = Some((models, next_cursor));
                }
                AdapterEvent::Session { id, event } => {
                    let session = &self.session;
                    if id.is_exact_session(
                        &session.binding_digest,
                        &session.owner,
                        &session.external_session_id,
                    ) {
                        self.pending_session_events.push(event);
                    }
                }
                AdapterEvent::TurnStarted { id }
                    if id.is_exact_session(
                        &self.session.binding_digest,
                        &self.session.owner,
                        &self.session.external_session_id,
                    ) =>
                {
                    self.turn_started = true;
                }
                AdapterEvent::IgnoredLate
                | AdapterEvent::IgnoredDuplicate
                | AdapterEvent::Absorbed => {}
                _ => {
                    return Err(AdapterPumpError::Frame(FrameFailure::kind_only(
                        FrameFailureKind::AdapterRejected,
                    )));
                }
            }
        }
        if catalog.is_none() && egress.iter().all(|value| value.token().idle_writable()) {
            return crate::adapter_pump::write_idle_egress(&mut self.adapter, egress, transport);
        }
        if egress.len() > 1
            || egress
                .iter()
                .any(|value| value.token().is_control() || value.token().request_id().is_none())
            || (!egress.is_empty() && catalog.as_ref().is_none_or(|(_, cursor)| cursor.is_none()))
        {
            return Err(AdapterPumpError::Frame(FrameFailure::kind_only(
                FrameFailureKind::IdleEgress,
            )));
        }
        if let Some((models, next_cursor)) = catalog {
            let count = self
                .session
                .models
                .len()
                .checked_add(models.len())
                .ok_or(AdapterPumpError::BatchCapacity)?;
            if count > LIMITS.wire.models_or_config_entries as usize {
                return Err(AdapterPumpError::BatchCapacity);
            }
            self.session.models.extend(models);
            self.session.next_model_cursor = next_cursor;
        }
        for value in egress {
            let resolution = EgressResolution::from(transport.write(value.frame()));
            self.adapter
                .resolve_egress(value.into_token(), resolution)?;
        }
        Ok(())
    }
}
