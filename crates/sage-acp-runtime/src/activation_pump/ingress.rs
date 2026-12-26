use super::*;
use crate::adapter_pump::ingress::unadmittable::{
    DecodedStep, IngestFailure, StdoutRead, ingest_frame, route_unadmittable_envelope,
};
use sage_acp_core::{AdapterBatch, Frame, hex, validate_models};

impl<A: HarnessAdapter, J: ActivationJournal, R: ResourceMapper> ActivationPump<A, J, R> {
    pub(crate) async fn read_stdout(
        &mut self,
        read: StdoutRead<'_>,
        now_millis: i64,
    ) -> Result<bool, ActivationPumpError> {
        self.ensure_live()?;
        let accepted = self.accept_step(read, now_millis).await;
        self.closing_on_error(accepted)
    }

    async fn accept_step(
        &mut self,
        read: StdoutRead<'_>,
        now_millis: i64,
    ) -> Result<bool, ActivationPumpError> {
        let batch = match DecodedStep::read(&mut self.decoder, read)? {
            DecodedStep::None => return Ok(false),
            DecodedStep::Unadmittable(envelope) => {
                route_unadmittable_envelope(&mut self.adapter, *envelope)?
            }
            DecodedStep::Frame(frame) if self.stdout_preamble.skips(&frame) => None,
            DecodedStep::Frame(frame)
                if self.is_ready_handoff_available_commands_update(&frame) =>
            {
                self.adapter.receive_command_update(&frame)?;
                None
            }
            DecodedStep::Frame(frame) => {
                match ingest_frame(&mut self.adapter, &frame, &self.resources) {
                    Ok(batch) => batch,
                    Err(IngestFailure::Frame(failure)) => return Err(failure.into()),
                    Err(IngestFailure::Adapter(error)) => {
                        if error == AdapterRuntimeError::ApprovalBridgeUnavailable {
                            self.fail_closed_at(ActivationStartupStep::ApprovalBridge);
                        }
                        return Err(error.into());
                    }
                }
            }
        };
        if let Some(batch) = batch {
            self.accept_batch(batch, now_millis).await?;
        }
        Ok(true)
    }

    fn is_ready_handoff_available_commands_update(&self, frame: &Frame) -> bool {
        self.phase == Phase::Ready
            && self.ready.as_ref().is_some_and(|ready| {
                super::is_available_commands_update(frame, ready.external_session_id.as_str())
            })
            && self.adapter.decode_ingress(frame).is_ok()
    }

    async fn accept_batch(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
    ) -> Result<(), ActivationPumpError> {
        if batch.actual_bytes() > LIMITS.queues.journal_bytes_per_transaction as usize {
            return Err(ActivationPumpError::Capacity);
        }
        let (events, egress) = batch.into_parts();
        if events.len() > LIMITS.queues.journal_facts_per_transaction as usize {
            return Err(ActivationPumpError::Capacity);
        }
        let mut ready = None;
        for event in events {
            match event {
                AdapterEvent::Initialized { capabilities } => {
                    if self.phase != Phase::AwaitingInitialized || self.capabilities.is_some() {
                        return Err(ActivationPumpError::Intent);
                    }
                    if self.adapter.capabilities().as_ref() != Some(&capabilities) {
                        return Err(ActivationPumpError::Intent);
                    }
                    self.capabilities = Some(capabilities::intersect(
                        &self.intent.curated_ceiling,
                        &capabilities,
                        &self.intent.sage_policy,
                    )?);
                    self.phase = Phase::Initialized;
                }
                AdapterEvent::Models {
                    models,
                    next_cursor,
                } => self.accept_models(models, next_cursor)?,
                AdapterEvent::SessionReady { id, loaded } => {
                    if self.phase != Phase::AwaitingSession || ready.is_some() || !egress.is_empty()
                    {
                        return Err(ActivationPumpError::Intent);
                    }
                    ready = Some(self.validate_session_ready(id, loaded)?);
                }
                AdapterEvent::Session { id, event } => {
                    self.pending_session.push_with((id, event), |old, new| {
                        old.0 == new.0 && old.1.superseded_by(&new.1)
                    });
                }
                AdapterEvent::IgnoredLate
                | AdapterEvent::IgnoredDuplicate
                | AdapterEvent::Absorbed => {}
                AdapterEvent::Error(_)
                | AdapterEvent::Unsupported(_)
                | AdapterEvent::Acknowledged
                | AdapterEvent::SteerWaiting { .. }
                | AdapterEvent::SteerResponse { .. }
                | AdapterEvent::Turn { .. }
                | AdapterEvent::TurnStarted { .. }
                | AdapterEvent::TerminalReason { .. }
                | AdapterEvent::Item { .. }
                | AdapterEvent::ChildThreadItem { .. }
                | AdapterEvent::ChildLiveItem { .. }
                | AdapterEvent::ChildTurnStatus { .. }
                | AdapterEvent::FilePair { .. }
                | AdapterEvent::ActivityItem(_)
                | AdapterEvent::Usage { .. }
                | AdapterEvent::TurnSpend { .. }
                | AdapterEvent::PermissionRequest { .. }
                | AdapterEvent::PermissionResolved { .. } => {
                    return Err(ActivationPumpError::Intent);
                }
            }
        }
        for value in egress {
            if value.token().is_reply() {
                self.enqueue(value)?;
            } else if self.phase.admits_initialization_request(ready.is_some()) {
                self.enqueue_initialization(value)?;
            } else if self.phase == Phase::Initialized && value.token().is_notification() {
                self.enqueue(value)?;
            } else {
                return Err(ActivationPumpError::Intent);
            }
        }
        if let Some(value) = ready {
            self.commit_ready(value, now_millis).await?;
        } else if self.phase == Phase::Initialized && nothing_queued(&self.egress) {
            self.queue_session()?;
        }
        Ok(())
    }

    pub(super) fn enqueue_initialization(
        &mut self,
        value: AdapterEgress,
    ) -> Result<(), ActivationPumpError> {
        if value.token().request_id().is_none() || value.token().is_control() {
            return Err(ActivationPumpError::Intent);
        }
        if self.initialization_requests >= LIMITS.queues.outstanding_rpc_per_session {
            let _ = self
                .adapter
                .resolve_egress(value.into_token(), EgressResolution::QueueRejected);
            return Err(ActivationPumpError::Capacity);
        }
        self.initialization_requests += 1;
        self.enqueue(value)
    }

    fn validate_session_ready(
        &mut self,
        id: sage_acp_core::AdapterIdentity,
        loaded: bool,
    ) -> Result<ActivatedSession, ActivationPumpError> {
        let mode_matches = match &self.intent.mode {
            ActivationMode::New { .. } => !loaded,
            ActivationMode::Resume {
                external_session_id,
                ..
            } => !loaded && &id.external_id == external_session_id,
            ActivationMode::Load {
                external_session_id,
            } => loaded && &id.external_id == external_session_id,
        };
        if !mode_matches
            || id.binding_digest != self.intent.binding_digest
            || id.runtime_epoch != self.intent.owner.runtime_epoch
            || id.session_id != self.intent.owner.session_id
            || id.turn_id.is_some()
            || id.turn_client_message_id.is_some()
            || self.capabilities.is_none()
        {
            return Err(ActivationPumpError::Intent);
        }
        Ok(ActivatedSession {
            binding_digest: self.intent.binding_digest,
            owner: self.intent.owner.clone(),
            external_session_id: id.external_id,
            capabilities: self.capabilities.take().expect("capabilities checked"),
            models: std::mem::take(&mut self.models),
            next_model_cursor: self.next_model_cursor.take(),
        })
    }

    async fn commit_ready(
        &mut self,
        ready: ActivatedSession,
        now_millis: i64,
    ) -> Result<(), ActivationPumpError> {
        let capabilities_json = serde_json::to_string(&ready.capabilities)
            .map_err(|_| ActivationPumpError::Capacity)?;
        let command = CompleteActivationCommand {
            owner: ready.owner.clone(),
            binding_digest: hex(&ready.binding_digest),
            artifact_digest: self.intent.artifact_digest.clone(),
            external_session_id: ready.external_session_id.clone(),
            capabilities_json,
            now_millis,
        };
        match self.journal.commit_ready(command).await {
            Ok(receipt) if receipt.projection_revision != ProjectionRevision::ZERO => {
                self.ready = Some(ready);
                self.phase = Phase::Ready;
                Ok(())
            }
            Err(ActivationJournalError::Rejected) => {
                self.fail_closed_at(ActivationStartupStep::ActivationCommit);
                Err(ActivationPumpError::TeardownRequired)
            }
            Err(ActivationJournalError::BootstrapRequired) => {
                self.phase = Phase::RecoveryRequired;
                Err(ActivationPumpError::BootstrapRequired)
            }
            Ok(_)
            | Err(
                ActivationJournalError::CommitUnknown | ActivationJournalError::RecoveryRequired,
            ) => {
                self.phase = Phase::RecoveryRequired;
                Err(ActivationPumpError::RecoveryRequired)
            }
        }
    }

    fn accept_models(
        &mut self,
        values: Vec<AdapterModel>,
        next_cursor: Option<PageCursor>,
    ) -> Result<(), ActivationPumpError> {
        if !matches!(self.phase, Phase::Initialized | Phase::AwaitingSession) {
            return Err(ActivationPumpError::Intent);
        }
        self.models.extend(values);
        if self.models.len() > LIMITS.wire.models_or_config_entries as usize
            || validate_models(&self.models).is_err()
        {
            return Err(ActivationPumpError::Capacity);
        }
        self.next_model_cursor = next_cursor;
        Ok(())
    }

    pub(super) fn retry_zero_bytes(&mut self) -> Result<(), ActivationPumpError> {
        match self.phase {
            Phase::InitializeQueued if self.initialize_attempts < 2 => self.queue_initialize(),
            Phase::SessionQueued if self.session_attempts < 2 => self.queue_session(),
            _ => Err(ActivationPumpError::RetryExhausted),
        }
    }

    pub(super) fn advance_after_write(&mut self) -> Result<(), ActivationPumpError> {
        match self.phase {
            Phase::InitializeQueued => self.phase = Phase::AwaitingInitialized,
            Phase::SessionQueued => self.phase = Phase::AwaitingSession,
            Phase::Initialized if nothing_queued(&self.egress) => self.queue_session()?,
            _ => {}
        }
        Ok(())
    }
}
