use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, HarnessAdapter, ResourceMapper,
};
use sage_core::limits::LIMITS;

#[cfg(any(test, feature = "test-support"))]
use super::payload::finalize_event_payload;
use super::{
    AdapterPump,
    batch_journal::AdapterBatchJournal,
    coalescer::DeferredIngressState,
    error::{AdapterPumpError, NonfatalRefusal},
    events::DurableAdapterEvent,
    normalize::{control_critical, validate_batch},
};

mod decode;
mod harness_turn;
mod held;
mod request_deadlines;
mod shape;
mod teardown;
pub(crate) mod unadmittable;
use shape::IngestMode;
use unadmittable::{DecodedStep, recover_or_route_dense_frame, route_unadmittable_envelope};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn push_stdout_chunk(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_chunk(chunk) {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => return self.latch_frame(failure),
            Err(error) => return Err(error),
        };
        self.accept_optional(frame, now_millis, IngestMode::Immediate)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn drain_stdout(&mut self, now_millis: i64) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_pending() {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => return self.latch_frame(failure),
            Err(error) => return Err(error),
        };
        self.accept_optional(frame, now_millis, IngestMode::Immediate)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn finish_stdout(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_finish() {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => return self.latch_frame(failure),
            Err(error) => return Err(error),
        };
        self.accept_optional(frame, now_millis, IngestMode::Immediate)
            .await
    }

    pub(crate) async fn push_stdout_chunk_deferred(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_chunk(chunk) {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => {
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => return Err(error),
        };
        self.accept_optional(frame, now_millis, IngestMode::Deferred)
            .await
    }

    pub(crate) async fn drain_stdout_deferred(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_pending() {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => {
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => return Err(error),
        };
        self.accept_optional(frame, now_millis, IngestMode::Deferred)
            .await
    }

    pub(crate) async fn drain_stdout_after_config_rejection(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let step = match self.decode_pending() {
            Ok(step) => step,
            Err(AdapterPumpError::Frame(failure)) => {
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => return Err(error),
        };
        let frame = match step {
            DecodedStep::None => return Ok(false),
            DecodedStep::Unadmittable(envelope) => {
                return self
                    .accept_unadmittable(envelope, now_millis, IngestMode::Deferred)
                    .await;
            }
            DecodedStep::Frame(frame) => frame,
        };
        self.enforce_provisional_deadline(now_millis)?;
        let decoded = match self.adapter.decode_ingress(&frame) {
            Ok(decoded) => decoded,
            Err(structural_error) => {
                match recover_or_route_dense_frame(
                    &mut self.adapter,
                    &frame,
                    structural_error,
                    &self.resources,
                ) {
                    Ok(Some(batch)) => {
                        self.accept_batch(batch, now_millis, IngestMode::Deferred)
                            .await?;
                        return Ok(true);
                    }
                    Ok(None) => return Ok(true),
                    Err(failure) => return self.fail_deferred_frame(failure).await,
                }
            }
        };
        match self
            .adapter
            .ingest_decoded(&frame, decoded, &self.resources)
        {
            Ok(batch) => {
                self.refresh_provisional_deadline(now_millis);
                self.accept_ingested(batch, now_millis, IngestMode::Deferred)
                    .await?
            }
            Err(error) if NonfatalRefusal::from_adapter(&error).is_some() => {}
            Err(AdapterRuntimeError::MandatoryDenyTeardown) => {
                return self
                    .fail_deferred_mandatory_deny(IngestMode::Deferred)
                    .await;
            }
            Err(AdapterRuntimeError::Frame) => {
                let failure = sage_acp_core::FrameFailure::from_adapter(
                    &frame,
                    self.adapter.frame_rejection_note(),
                );
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => {
                if !self.pending.is_empty() {
                    let _ = self.flush_deferred().await;
                }
                self.pending.clear();
                self.teardown = true;
                return Err(error.into());
            }
        }
        Ok(true)
    }

    pub async fn finish_stdout_deferred(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match self.decode_finish() {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => {
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => return Err(error),
        };
        let accepted = self.accept_last_frame(frame, now_millis).await?;
        if !self.decoder.has_pending_input() {
            self.flush_deferred().await?;
        }
        Ok(accepted)
    }

    pub(crate) fn has_pending_stdout_input(&self) -> bool {
        !self.next_turn_started && self.decoder.has_pending_input()
    }

    pub(crate) async fn flush_deferred_if_needed(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        self.enforce_provisional_deadline(now_millis)?;
        if matches!(
            self.pending.state(now_millis),
            DeferredIngressState::FlushNeeded { .. }
        ) {
            self.flush_deferred().await
        } else {
            Ok(false)
        }
    }

    pub(crate) async fn flush_deferred(&mut self) -> Result<bool, AdapterPumpError> {
        self.ensure_live()?;
        if self.pending.is_empty() {
            return Ok(false);
        }
        self.commit_pending(Vec::new()).await?;
        Ok(true)
    }

    async fn accept_unadmittable(
        &mut self,
        envelope: sage_acp_core::ScannedEnvelope,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<bool, AdapterPumpError> {
        self.ensure_live()?;
        match route_unadmittable_envelope(&mut self.adapter, envelope) {
            Ok(Some(batch)) => {
                self.accept_batch(batch, now_millis, mode).await?;
                Ok(true)
            }
            Ok(None) => Ok(true),
            Err(failure) => self.fail_frame_for_mode(mode, failure).await,
        }
    }

    pub(super) async fn accept_optional(
        &mut self,
        step: DecodedStep,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match step {
            DecodedStep::None => return Ok(false),
            DecodedStep::Unadmittable(envelope) => {
                return self.accept_unadmittable(envelope, now_millis, mode).await;
            }
            DecodedStep::Frame(frame) => frame,
        };
        self.ensure_live()?;
        self.enforce_provisional_deadline(now_millis)?;
        let decoded = match self.adapter.decode_ingress(&frame) {
            Ok(decoded) => decoded,
            Err(structural_error) => {
                if self.skip_stdout_preamble(&frame) {
                    return Ok(false);
                }
                match recover_or_route_dense_frame(
                    &mut self.adapter,
                    &frame,
                    structural_error,
                    &self.resources,
                ) {
                    Ok(Some(batch)) => {
                        self.accept_batch(batch, now_millis, mode).await?;
                        return Ok(true);
                    }
                    Ok(None) => return Ok(true),
                    Err(failure) => return self.fail_frame_for_mode(mode, failure).await,
                }
            }
        };
        self.stdout_preamble = None;
        let batch = match self
            .adapter
            .ingest_decoded(&frame, decoded, &self.resources)
        {
            Ok(batch) => {
                self.refresh_provisional_deadline(now_millis);
                batch
            }
            Err(AdapterRuntimeError::MandatoryDenyTeardown) => {
                return self.fail_deferred_mandatory_deny(mode).await;
            }
            Err(AdapterRuntimeError::Frame) => {
                let failure = sage_acp_core::FrameFailure::from_adapter(
                    &frame,
                    self.adapter.frame_rejection_note(),
                );
                return self.fail_frame_for_mode(mode, failure).await;
            }
            Err(error) if let Some(refusal) = NonfatalRefusal::from_adapter(&error) => {
                if matches!(mode, IngestMode::Deferred) && !self.pending.is_empty() {
                    self.flush_deferred().await?;
                }
                if matches!(refusal, NonfatalRefusal::SignIn) {
                    self.fail_turn_for_sign_in(now_millis, frame.len()).await?;
                }
                return Err(refusal.into());
            }
            Err(error) => {
                if matches!(mode, IngestMode::Deferred) && !self.pending.is_empty() {
                    let _ = self.flush_deferred().await;
                }
                self.pending.clear();
                self.teardown = true;
                return Err(error.into());
            }
        };
        self.accept_ingested(batch, now_millis, mode).await?;
        Ok(true)
    }

    async fn accept_batch(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<(), AdapterPumpError> {
        let source_bytes = batch.actual_bytes();
        let (events, egress) = batch.into_parts();
        if let Err(error) = validate_batch(&events, &egress, source_bytes) {
            return self.fail_deferred_protocol(mode, error).await;
        }
        let mut prospective_terminal = self.terminal;
        let mut facts = Vec::new();
        let mut writes = Vec::new();
        if facts.try_reserve_exact(events.len()).is_err() {
            return self
                .fail_deferred_protocol(mode, AdapterPumpError::BatchCapacity)
                .await;
        }
        for event in events {
            if let Some(file) = self.written_file(&event, prospective_terminal)
                && writes.try_reserve(1).is_ok()
            {
                writes.push(file);
            }
            if let AdapterEvent::TurnStarted { id } = &event {
                if let Err(error) = self.accept_turn_started(id, prospective_terminal) {
                    return self.fail_deferred_protocol(mode, error).await;
                }
                continue;
            }
            if let AdapterEvent::SteerResponse {
                request_id,
                accepted,
            } = &event
                && self.pending_steer_request == Some(*request_id)
            {
                self.steer_response = Some(*accepted);
            }
            let fact = match self.normalize(event, now_millis, prospective_terminal) {
                Ok(value) => value,
                Err(error) => return self.fail_deferred_protocol(mode, error).await,
            };
            if let Some(fact) = fact {
                #[cfg(feature = "fixture")]
                if matches!(
                    &fact.event,
                    DurableAdapterEvent::Item { .. }
                        | DurableAdapterEvent::ChildThreadItem { .. }
                        | DurableAdapterEvent::ChildLiveItem { .. }
                        | DurableAdapterEvent::ActivityItem(_)
                ) {
                    self.journal.first_normalized_item_accepted();
                }
                if let DurableAdapterEvent::Turn { state, .. } = &fact.event
                    && state.is_terminal()
                {
                    prospective_terminal = Some(*state);
                }
                facts.push(fact);
            }
        }
        let room =
            (LIMITS.queues.journal_facts_per_transaction as usize).saturating_sub(facts.len());
        let mut writes = self.agent_writes(writes, room, now_millis).await;
        if facts.try_reserve(writes.len()).is_ok() {
            facts.append(&mut writes);
        }

        #[cfg(any(test, feature = "test-support"))]
        if matches!(mode, IngestMode::Immediate) {
            let mut durable = Vec::new();
            if durable.try_reserve_exact(facts.len()).is_err() {
                return self.fail_capacity(AdapterPumpError::BatchCapacity);
            }
            let mut exact_batch_bytes = 0usize;
            for mut fact in facts {
                let exact_bytes = match finalize_event_payload(&mut fact.event) {
                    Ok(Some(bytes)) => bytes,
                    Ok(None) => fact.exact_payload_bytes.unwrap_or(fact.payload_bytes),
                    Err(error) => return self.fail_deferred_protocol(mode, error).await,
                };
                exact_batch_bytes = exact_batch_bytes.saturating_add(exact_bytes);
                if exact_batch_bytes > LIMITS.queues.journal_bytes_per_transaction as usize {
                    return self.fail_capacity(AdapterPumpError::BatchCapacity);
                }
                durable.push(fact.event);
            }
            return self.commit_and_egress(durable, source_bytes, egress).await;
        }

        let force = !egress.is_empty() || facts.iter().any(control_critical);
        if self.pending.would_exceed(&facts, source_bytes) && !self.pending.is_empty() {
            self.commit_pending(Vec::new()).await?;
        }
        if self.pending.would_exceed(&facts, source_bytes) {
            return self.fail_capacity(AdapterPumpError::BatchCapacity);
        }
        if let Err(error) = self.pending.push(facts, source_bytes, now_millis) {
            return self.fail_capacity(error);
        }
        let threshold = matches!(
            self.pending.state(now_millis),
            DeferredIngressState::FlushNeeded { .. }
        );
        if (force && (!self.pending.is_empty() || !egress.is_empty())) || threshold {
            self.commit_pending(egress).await?;
        }
        Ok(())
    }

    async fn commit_pending(&mut self, egress: Vec<AdapterEgress>) -> Result<(), AdapterPumpError> {
        let (durable, actual_bytes) = self.pending.take().inspect_err(|_| {
            self.teardown = true;
        })?;
        self.commit_and_egress(durable, actual_bytes, egress).await
    }
}
