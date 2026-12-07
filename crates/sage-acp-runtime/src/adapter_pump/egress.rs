use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution, EgressTransport,
    FrameWriteOutcome, HarnessAdapter, ReservedQueue, ResourceMapper,
};
use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    lifecycle::ServerRequestState,
};
use sage_core::limits::LIMITS;

use super::{
    AdapterPump, FlushDisposition, QueueDisposition,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::AdapterPumpError,
};

pub(super) fn queue() -> Result<ReservedQueue<AdapterEgress>, AdapterPumpError> {
    let cancelled_permissions = LIMITS.queues.server_requests_per_session as usize;
    ReservedQueue::new(
        LIMITS.queues.egress_frames as usize + cancelled_permissions,
        LIMITS.queues.egress_bytes as usize,
        LIMITS.queues.egress_control_frames_inside_total as usize + cancelled_permissions,
        LIMITS.queues.egress_control_bytes_inside_total as usize,
    )
    .map(|queue| {
        queue
            .with_prompt_reserve(sage_core::limits::PROMPT_EGRESS_RESERVE_BYTES)
            .with_control_reserve(cancelled_permissions)
    })
    .map_err(|_| AdapterPumpError::Backpressure)
}

pub(crate) fn write_idle_egress(
    adapter: &mut impl HarnessAdapter,
    egress: Vec<AdapterEgress>,
    transport: &mut impl EgressTransport,
) -> Result<(), AdapterPumpError> {
    if egress.iter().any(|value| !value.token().idle_writable()) {
        return Err(AdapterPumpError::Frame(
            sage_acp_core::FrameFailure::kind_only(sage_acp_core::FrameFailureKind::IdleEgress),
        ));
    }
    for value in egress {
        if value.token().is_mandatory() {
            adapter
                .commit_mandatory_egress(value.token())
                .map_err(|_| AdapterPumpError::TeardownRequired)?;
        }
        adapter
            .resolve_egress(value.token().clone(), EgressResolution::Queued)
            .map_err(|_| AdapterPumpError::TeardownRequired)?;
        let resolution = EgressResolution::from(transport.write(value.frame()));
        let result = adapter.resolve_egress(value.into_token(), resolution);
        if resolution != EgressResolution::Written || result.is_err() {
            return Err(AdapterPumpError::TeardownRequired);
        }
    }
    Ok(())
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub fn queue_command(
        &mut self,
        command: AdapterCommand,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        if matches!(command, AdapterCommand::Cancel) {
            return Err(AdapterPumpError::Intent);
        }
        self.ensure_live()?;
        let egress = self.adapter.command(command)?;
        self.enqueue(egress)
    }

    pub async fn resolve_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: sage_acp_protocol::permissions::PermissionDecision,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        self.ensure_live()?;
        let Some(pending) = self
            .pending_permissions
            .iter()
            .find(|pending| &pending.intent.request_id == request_id)
        else {
            let withdrawn = self
                .withdrawn_permissions
                .iter()
                .position(|id| id == request_id);
            return match withdrawn {
                Some(index) => {
                    self.withdrawn_permissions.remove(index);
                    Ok(())
                }
                None => Err(AdapterPumpError::Intent),
            };
        };
        if pending.settles_as.is_some() {
            return Err(AdapterPumpError::Intent);
        }
        if decision == sage_acp_protocol::permissions::PermissionDecision::Ask {
            let None = sage_acp_core::resolve_later_permission(
                request_id,
                &sage_acp_protocol::permissions::PermissionDecision::Ask,
                None,
            )
            .map_err(|_| AdapterPumpError::Intent)?
            else {
                return Err(AdapterPumpError::Intent);
            };
            return Ok(());
        }
        let allowed = decision.resolves_allowed();
        let intent = pending.intent.clone();
        let egress = self.adapter.command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(intent.external_request_id.as_str())
                .map_err(|_| AdapterPumpError::Intent)?,
            decision,
        })?;
        if egress.token().is_mandatory()
            && self
                .adapter
                .commit_mandatory_egress(egress.token())
                .is_err()
        {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired);
        }
        let (committed, settles_as) = if allowed {
            (
                ServerRequestState::AllowCommitted,
                ServerRequestState::ResolvedAllowed,
            )
        } else {
            (
                ServerRequestState::DeclineCommitted,
                ServerRequestState::ResolvedDeclined,
            )
        };
        let revision = match self
            .journal
            .transition_permission(&intent, committed, now_millis)
            .await
        {
            Ok(revision) => revision,
            Err(error @ PumpJournalError::CommitUnknown) => {
                self.teardown = true;
                return Err(AdapterPumpError::Journal(error));
            }
            Err(PumpJournalError::Rejected) => {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired);
            }
        };
        self.publish_revision(revision)?;
        self.enqueue(egress)?;
        let revision = match self
            .journal
            .transition_permission(&intent, ServerRequestState::ResponseQueued, now_millis)
            .await
        {
            Ok(revision) => revision,
            Err(error @ PumpJournalError::CommitUnknown) => {
                self.teardown = true;
                return Err(AdapterPumpError::Journal(error));
            }
            Err(PumpJournalError::Rejected) => {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired);
            }
        };
        let pending = self
            .pending_permissions
            .iter_mut()
            .find(|pending| &pending.intent.request_id == request_id)
            .ok_or(AdapterPumpError::TeardownRequired)?;
        pending.settles_as = Some(settles_as);
        self.publish_revision(revision)
    }

    pub fn queue_prompt(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: &RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        self.ensure_live()?;
        let active = &self.intent.active_turn;
        if client_message_id != &active.client_message_id || self.terminal.is_some() {
            return Err(AdapterPumpError::NoActiveTurn);
        }
        let egress = self.adapter.command(AdapterCommand::Prompt {
            prompt,
            client_message_id: client_message_id.clone(),
            access_mode,
        })?;
        self.enqueue(egress)
    }

    pub fn queue_steer(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: RequiredText<512>,
    ) -> Result<(QueueDisposition, u64), AdapterPumpError> {
        self.ensure_live()?;
        if self.terminal.is_some() {
            return Err(AdapterPumpError::NoActiveTurn);
        }
        let item = super::steer::steered_prompt_item(&prompt, &client_message_id)
            .map_err(|_| AdapterPumpError::Intent)?;
        let egress = self
            .adapter
            .command(AdapterCommand::Steer {
                prompt,
                client_message_id,
            })
            .map_err(|error| match error {
                AdapterRuntimeError::Operation | AdapterRuntimeError::UnsupportedCommand => {
                    AdapterPumpError::Intent
                }
                other => AdapterPumpError::Adapter(other),
            })?;
        let request_id = egress
            .token()
            .request_id()
            .ok_or(AdapterPumpError::Intent)?;
        let disposition = self.enqueue(egress)?;
        self.pending_steer_request = Some(request_id);
        self.pending_steer_item = Some(Box::new(item));
        self.steer_response = None;
        Ok((disposition, request_id))
    }

    pub fn take_steer_response(&mut self, request_id: u64) -> Option<bool> {
        if self.pending_steer_request != Some(request_id) {
            return None;
        }
        let response = self.steer_response.take()?;
        self.pending_steer_request = None;
        self.pending_steer_item = None;
        Some(response)
    }

    pub(crate) fn expire_steer(&mut self, request_id: u64) {
        if self.pending_steer_request == Some(request_id) {
            self.pending_steer_request = None;
            self.pending_steer_item = None;
            self.steer_response = None;
        }
    }

    pub fn flush_one<T: EgressTransport>(
        &mut self,
        transport: &mut T,
    ) -> Result<FlushDisposition, AdapterPumpError> {
        self.ensure_live()?;
        let Some(egress) = self.egress.pop() else {
            return Ok(FlushDisposition::Idle);
        };
        let mandatory = egress.token().is_mandatory();
        let written_permission = egress
            .token()
            .deny_request()
            .and_then(|(request, replay)| (!replay).then_some(request.to_owned()))
            .or_else(|| egress.token().allow_request().map(str::to_owned));
        let outcome = transport.write(egress.frame());
        let resolution = EgressResolution::from(outcome);
        let disposition = match outcome {
            FrameWriteOutcome::Complete => FlushDisposition::Written,
            FrameWriteOutcome::ZeroByteFailure => FlushDisposition::ZeroBytes,
            FrameWriteOutcome::DeliveryUnknown { .. } => FlushDisposition::DeliveryUnknown,
        };
        let result = self.adapter.resolve_egress(egress.into_token(), resolution);
        let delivery_unknown = disposition == FlushDisposition::DeliveryUnknown;
        if delivery_unknown || (mandatory && disposition != FlushDisposition::Written) {
            self.teardown = true;
        }
        if result.is_err() {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired);
        }
        if disposition == FlushDisposition::Written
            && let Some(request) = written_permission
            && let Some(pending) = self
                .pending_permissions
                .iter_mut()
                .find(|pending| pending.intent.external_request_id.as_str() == request)
            && pending.settles_as.is_some()
            && pending.intent.external_request_id.as_str() == request
            && !pending.written
        {
            pending.written = true;
        }
        if delivery_unknown {
            Ok(disposition)
        } else if self.teardown {
            Err(AdapterPumpError::TeardownRequired)
        } else {
            Ok(disposition)
        }
    }

    pub async fn settle_written_permission(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let Some(index) = self
            .pending_permissions
            .iter()
            .position(|pending| pending.written)
        else {
            return Ok(false);
        };
        let pending = &self.pending_permissions[index];
        if !pending.written {
            return Ok(false);
        }
        let intent = pending.intent.clone();
        let settles_as = pending
            .settles_as
            .ok_or(AdapterPumpError::TeardownRequired)?;
        let revision = match self
            .journal
            .transition_permission(&intent, settles_as, now_millis)
            .await
        {
            Ok(revision) => revision,
            Err(error @ PumpJournalError::CommitUnknown) => {
                self.teardown = true;
                return Err(AdapterPumpError::Journal(error));
            }
            Err(PumpJournalError::Rejected) => {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired);
            }
        };
        self.pending_permissions.swap_remove(index);
        self.publish_revision(revision)?;
        Ok(true)
    }

    pub(super) fn enqueue(
        &mut self,
        value: AdapterEgress,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        self.enqueue_with(value, false)
    }

    pub(super) fn enqueue_cancelled_permission(
        &mut self,
        value: AdapterEgress,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        self.enqueue_with(value, true)
    }

    fn enqueue_with(
        &mut self,
        value: AdapterEgress,
        reserved: bool,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        let token = value.token().clone();
        let mandatory = token.is_mandatory();
        let control = token.is_control();
        let bytes = value.frame().wire_len();
        let prompt = value.frame().class() == sage_acp_core::OutboundFrameClass::Prompt;
        let result = if control && reserved {
            self.egress
                .try_push_reserved_control_with(bytes, 0, || value)
        } else if control {
            self.egress.try_push_control_with(bytes, 0, || value)
        } else if prompt {
            self.egress.try_push_prompt_with(bytes, || value)
        } else {
            self.egress.try_push_data_with(bytes, || value)
        };
        if result.is_err() {
            let resolved = self
                .adapter
                .resolve_egress(token, EgressResolution::QueueRejected);
            if mandatory || resolved.is_err() {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired);
            }
            return Err(AdapterPumpError::Backpressure);
        }
        if self
            .adapter
            .resolve_egress(token, EgressResolution::Queued)
            .is_err()
        {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired);
        }
        Ok(QueueDisposition::Queued)
    }
}
