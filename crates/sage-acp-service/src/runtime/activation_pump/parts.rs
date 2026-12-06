use sage_acp_core::{
    adapter::{AdapterBatch, AdapterRuntimeError, HarnessAdapter, ResourceMapper},
    transport::Frame,
};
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

    pub fn with_pending_session_events(mut self, events: PendingSessionEvents) -> Self {
        self.pending_session_events = events;
        self
    }

    pub fn take_pending_session_events(&mut self) -> PendingSessionEvents {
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
    pub fn request_command_refresh(&self) {
        self.adapter.available_commands().request_refresh();
    }
    pub fn turn_started(&self) -> bool {
        self.turn_started
    }
    pub fn harness_turn_authority(&self) -> Option<sage_acp_core::adapter::HarnessTurnAuthority> {
        self.adapter.harness_turn_authority()
    }
    pub fn decline_started_turn(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
    ) -> Result<(), crate::runtime::AdapterPumpError> {
        let egress = self.adapter.decline_turn()?;
        self.turn_started = false;
        crate::runtime::adapter_pump::write_idle_egress(&mut self.adapter, egress, transport)
    }
    pub fn poll_title(
        &mut self,
        cancel: bool,
        transport: &mut impl crate::runtime::EgressTransport,
    ) -> Result<bool, crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::poll_title(
            &mut self.adapter,
            cancel,
            transport,
        )
    }

    pub fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        self.adapter.receive_command_update(frame)
    }

    pub fn validate_command_prompt(
        &self,
        prompt: &crate::transcript_quote::Prompt,
        access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<(), crate::runtime::HostError> {
        if let Some(refusal) = self.adapter.prompt_refusal(prompt, access) {
            return Err(crate::runtime::HostError::PromptRefused(refusal));
        }
        if let Some(revision) = prompt.command_revision {
            self.adapter
                .available_commands()
                .validate(revision, prompt.as_str())
                .map_err(|_| crate::runtime::HostError::Intent)?;
        }
        Ok(())
    }

    pub fn hydrate_model_config(&mut self, transport: &mut impl crate::runtime::EgressTransport) {
        crate::runtime::adapter_pump::session_config::hydrate_model_config(
            &mut self.adapter,
            transport,
        );
    }

    pub fn write_discovered_commands(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
    ) {
        crate::runtime::adapter_pump::session_config::write_discovered_commands(
            &mut self.adapter,
            transport,
        );
    }

    pub fn hydrate_goal(&mut self, transport: &mut impl crate::runtime::EgressTransport) {
        use sage_acp_core::adapter::EgressResolution;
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
    pub fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::goal::NativeRpcReply> {
        self.adapter.take_native_rpc_reply()
    }
    pub fn abandon_passive_read(&mut self) {
        self.adapter.abandon_passive_read();
    }
    pub fn write_goal(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        action: sage_acp_core::goal::GoalAction,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_goal(
            &mut self.adapter,
            transport,
            action,
        )
    }
    pub fn write_usage_read(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_usage_read(&mut self.adapter, transport)
    }
    pub fn write_terminals(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        action: &sage_acp_core::background_terminals::TerminalAction,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_terminals(
            &mut self.adapter,
            transport,
            action,
        )
    }
    pub fn write_control(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_control(
            &mut self.adapter,
            transport,
            control,
        )
    }
    pub fn write_child(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        read: &sage_acp_core::goal::NativeRead,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_child(
            &mut self.adapter,
            transport,
            read,
        )
    }
    pub fn write_release_fork(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        fork: &sage_acp_protocol::intent::ExternalId,
        committed: bool,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_release_fork(
            &mut self.adapter,
            transport,
            fork,
            committed,
        )
    }
    pub fn write_fork(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_fork(&mut self.adapter, transport)
    }
    pub fn accept_oversized_response(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        self.adapter.accept_oversized_response(id)
    }
    pub fn child_read_pending(&self) -> bool {
        self.adapter.child_read_pending()
    }
    pub fn skips_oversize_frames(&self) -> bool {
        self.adapter.skips_oversize_frames()
    }
    pub fn write_session_config(
        &mut self,
        transport: &mut impl crate::runtime::EgressTransport,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<(), crate::runtime::HostError> {
        crate::runtime::adapter_pump::session_config::write_config(
            &mut self.adapter,
            transport,
            intent,
        )
    }
    pub fn validate_ingress(
        &self,
        frame: &Frame,
    ) -> Result<(), sage_acp_core::transport::StructuralError> {
        self.adapter.validate_ingress(frame)
    }
    pub fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::transport::StructuralError,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adapter
            .recover_structural_frame(frame, error, &self.resources)
    }
    pub fn frame_rejection_note(&self) -> Option<&'static str> {
        self.adapter.frame_rejection_note()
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
        transport: &mut impl crate::runtime::EgressTransport,
    ) -> Result<(), crate::runtime::AdapterPumpError> {
        use crate::runtime::AdapterPumpError;
        use sage_acp_core::{
            adapter::{AdapterEvent, EgressResolution},
            transport::{FrameFailure, FrameFailureKind},
        };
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
            return crate::runtime::adapter_pump::write_idle_egress(
                &mut self.adapter,
                egress,
                transport,
            );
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
