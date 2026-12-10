use sage_acp_core::{AdapterBatch, AdapterRuntimeError, Frame, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::intent::session_event::PendingSessionEvents;
use sage_core::limits::LIMITS;

use super::ActivatedSession;

pub struct IdleActivationParts<A, J, R> {
    pub(super) adapter: A,
    pub(super) journal: J,
    pub(super) resources: R,
    pub(super) session: ActivatedSession,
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
    pub(crate) fn request_command_refresh(&self) {
        self.adapter.available_commands().request_refresh();
    }
    pub fn turn_started(&self) -> bool {
        self.turn_started
    }
    pub fn harness_turn_authority(&self) -> Option<sage_acp_core::HarnessTurnAuthority> {
        self.adapter.harness_turn_authority()
    }
    pub fn decline_started_turn(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<(), crate::AdapterPumpError> {
        let egress = self.adapter.decline_turn()?;
        self.turn_started = false;
        crate::adapter_pump::write_idle_egress(&mut self.adapter, egress, transport)
    }
    pub fn poll_title(
        &mut self,
        cancel: bool,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<bool, crate::HostError> {
        crate::adapter_pump::session_config::poll_title(&mut self.adapter, cancel, transport)
    }

    pub fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        self.adapter.receive_command_update(frame)
    }

    pub(crate) fn validate_command_prompt(
        &self,
        prompt: &sage_acp_core::Prompt,
        access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<(), crate::HostError> {
        if let Some(refusal) = self.adapter.prompt_refusal(prompt, access) {
            return Err(crate::HostError::PromptRefused(refusal));
        }
        if let Some(revision) = prompt.command_revision {
            self.adapter
                .available_commands()
                .validate(revision, prompt.as_str())
                .map_err(|_| crate::HostError::Intent)?;
        }
        Ok(())
    }

    pub(crate) fn hydrate_model_config(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) {
        crate::adapter_pump::session_config::hydrate_model_config(&mut self.adapter, transport);
    }

    pub(crate) fn write_discovered_commands(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) {
        crate::adapter_pump::session_config::write_discovered_commands(
            &mut self.adapter,
            transport,
        );
    }

    pub(crate) fn hydrate_goal(&mut self, transport: &mut impl sage_acp_core::EgressTransport) {
        use sage_acp_core::EgressResolution;
        let Ok(Some(egress)) = self.adapter.goal_get() else {
            return;
        };
        let resolution = EgressResolution::from(transport.write(egress.frame()));
        let _ = self.adapter.resolve_egress(egress.into_token(), resolution);
    }

    pub fn config_pending(&self) -> bool {
        self.adapter.config_pending()
    }
    pub fn native_rpc_pending(&self) -> bool {
        self.adapter.native_rpc_pending()
    }
    pub fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::NativeRpcReply> {
        self.adapter.take_native_rpc_reply()
    }
    pub fn abandon_passive_read(&mut self) {
        self.adapter.abandon_passive_read();
    }
    pub(crate) fn write_goal(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        action: sage_acp_core::GoalAction,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_goal(&mut self.adapter, transport, action)
    }
    pub(crate) fn write_usage_read(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_usage_read(&mut self.adapter, transport)
    }
    pub(crate) fn write_terminals(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        action: &sage_acp_core::TerminalAction,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_terminals(&mut self.adapter, transport, action)
    }
    pub(crate) fn write_control(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_control(&mut self.adapter, transport, control)
    }
    pub(crate) fn write_child(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        read: &sage_acp_core::NativeRead,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_child(&mut self.adapter, transport, read)
    }
    pub(crate) fn write_release_fork(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        fork: &sage_acp_protocol::intent::ExternalId,
        committed: bool,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_release_fork(
            &mut self.adapter,
            transport,
            fork,
            committed,
        )
    }
    pub(crate) fn write_fork(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_fork(&mut self.adapter, transport)
    }
    pub fn envelope_spec(&self) -> sage_acp_core::EnvelopeSpec {
        self.adapter.envelope_spec()
    }
    pub fn route_unadmittable(
        &mut self,
        envelope: sage_acp_core::ScannedEnvelope,
    ) -> Result<Option<AdapterBatch>, sage_acp_core::FrameFailure> {
        crate::adapter_pump::ingress::unadmittable::route_unadmittable_envelope(
            &mut self.adapter,
            envelope,
        )
    }
    pub fn recover_or_route_dense(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::StructuralError,
    ) -> Result<Option<AdapterBatch>, sage_acp_core::FrameFailure> {
        crate::adapter_pump::ingress::unadmittable::recover_or_route_dense_frame(
            &mut self.adapter,
            frame,
            error,
            &self.resources,
        )
    }
    pub fn child_read_pending(&self) -> bool {
        self.adapter.child_read_pending()
    }
    pub fn write_session_config(
        &mut self,
        transport: &mut impl sage_acp_core::EgressTransport,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<(), crate::HostError> {
        crate::adapter_pump::session_config::write_config(&mut self.adapter, transport, intent)
    }
    pub fn decode_ingress(
        &self,
        frame: &Frame,
    ) -> Result<serde_json::Value, sage_acp_core::StructuralError> {
        self.adapter.decode_ingress(frame)
    }
    pub fn validate_ingress(&self, frame: &Frame) -> Result<(), sage_acp_core::StructuralError> {
        self.adapter.validate_ingress(frame)
    }
    pub fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::StructuralError,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adapter
            .recover_structural_frame(frame, error, &self.resources)
    }
    pub fn frame_rejection_note(&self) -> Option<&'static str> {
        self.adapter.frame_rejection_note()
    }
    pub fn ingest_decoded_idle_frame(
        &mut self,
        frame: &Frame,
        value: serde_json::Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adapter.ingest_decoded(frame, value, &self.resources)
    }
    pub fn ingest_idle_frame(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adapter.ingest(frame, &self.resources)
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
                        session.runtime_epoch,
                        &session.session_id,
                        &session.external_session_id,
                    ) {
                        self.pending_session_events.push(event);
                    }
                }
                AdapterEvent::TurnStarted { id }
                    if id.is_exact_session(
                        &self.session.binding_digest,
                        self.session.runtime_epoch,
                        &self.session.session_id,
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
