use super::{
    coalescer::DeferredIngressState,
    normalize::{control_critical, validate_batch},
    *,
};

mod harness_turn;
mod held;
mod request_deadlines;
mod shape;
mod teardown;
use shape::IngestMode;

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    #[cfg(test)]
    pub(crate) async fn push_stdout_chunk(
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
        let frame = match self.decode_pending() {
            Ok(frame) => frame,
            Err(AdapterPumpError::Frame(failure)) => {
                return self.fail_deferred_frame(failure).await;
            }
            Err(error) => return Err(error),
        };
        let Some(frame) = frame else {
            return Ok(std::mem::take(&mut self.oversize_event));
        };
        self.enforce_provisional_deadline(now_millis)?;
        if let Err(structural_error) = self.adapter.validate_ingress(&frame) {
            match self
                .adapter
                .recover_structural_frame(&frame, structural_error, &self.resources)
            {
                Ok(batch) => {
                    self.accept_batch(batch, now_millis, IngestMode::Deferred)
                        .await?;
                    return Ok(true);
                }
                Err(_) => {
                    let failure = crate::acp::transport::FrameFailure::from_structure(
                        structural_error,
                        &frame,
                        self.adapter.frame_rejection_note(),
                    );
                    return self.fail_deferred_frame(failure).await;
                }
            }
        }
        match self.adapter.ingest(&frame, &self.resources) {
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
                let failure = crate::acp::transport::FrameFailure::from_adapter(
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

    pub(crate) async fn finish_stdout_deferred(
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

    /// Whether stdout this Turn still reads is buffered. Once the harness
    /// has started its next Turn, the rest is that Turn's.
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

    fn decode_chunk(&mut self, chunk: &[u8]) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Err(AdapterPumpError::Intent);
        }
        self.configure_oversize_mode();
        let was_aligned = self.decoder_frame_aligned;
        let frame = self.decoder.push_chunk(chunk).map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self
                .decoder
                .take_rejected_method()
                .or_else(|| crate::acp::transport::extract_wire_tag(chunk));
            AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        self.decoder_frame_aligned = match &frame {
            Some(_) => !self.decoder.has_pending_input(),
            None if self.oversize_event => !self.decoder.has_pending_input(),
            None => was_aligned && chunk.is_empty(),
        };
        Ok(frame)
    }

    fn decode_pending(&mut self) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(None);
        }
        self.configure_oversize_mode();
        let frame = self.decoder.drain_pending().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        if (frame.is_some() || self.oversize_event) && !self.decoder.has_pending_input() {
            self.decoder_frame_aligned = true;
        }
        Ok(frame)
    }

    fn decode_finish(&mut self) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(None);
        }
        let frame = self.decoder.finish().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        self.decoder_frame_aligned = !self.decoder.has_pending_input();
        Ok(frame)
    }

    fn configure_oversize_mode(&mut self) {
        self.decoder
            .set_oversize_skip(self.adapter.skips_oversize_frames());
        if self.adapter.child_read_pending() {
            self.decoder.enable_recoverable_oversize();
        } else {
            self.decoder.disable_recoverable_oversize();
        }
    }

    fn accept_oversize_event(&mut self) -> Result<(), AdapterPumpError> {
        if self.decoder.take_skipped_oversize() {
            self.adapter.oversize_frame_skipped();
            self.oversize_event = true;
        }
        if let Some(id) = self.decoder.take_oversize_id() {
            self.adapter.accept_oversized_response(id).map_err(|_| {
                AdapterPumpError::Frame(crate::acp::transport::FrameFailure::kind_only(
                    crate::acp::transport::FrameFailureKind::OversizedAnswer,
                ))
            })?;
            self.oversize_event = true;
            self.configure_oversize_mode();
        }
        Ok(())
    }

    async fn accept_optional(
        &mut self,
        frame: Option<Frame>,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<bool, AdapterPumpError> {
        let Some(frame) = frame else {
            return Ok(std::mem::take(&mut self.oversize_event));
        };
        self.ensure_live()?;
        self.enforce_provisional_deadline(now_millis)?;
        if let Err(structural_error) = self.adapter.validate_ingress(&frame) {
            if self.skip_stdout_preamble(&frame) {
                return Ok(false);
            }
            if let Ok(batch) =
                self.adapter
                    .recover_structural_frame(&frame, structural_error, &self.resources)
            {
                self.accept_batch(batch, now_millis, mode).await?;
                return Ok(true);
            }
            let failure = crate::acp::transport::FrameFailure::from_structure(
                structural_error,
                &frame,
                self.adapter.frame_rejection_note(),
            );
            return self.fail_frame_for_mode(mode, failure).await;
        }
        self.stdout_preamble = None;
        let batch = match self.adapter.ingest(&frame, &self.resources) {
            Ok(batch) => {
                self.refresh_provisional_deadline(now_millis);
                batch
            }
            Err(AdapterRuntimeError::MandatoryDenyTeardown) => {
                return self.fail_deferred_mandatory_deny(mode).await;
            }
            Err(AdapterRuntimeError::Frame) => {
                let failure = crate::acp::transport::FrameFailure::from_adapter(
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
                #[cfg(feature = "acp-fixture")]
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
        // Write records follow every item, so a file pair stays beside its
        // item. Those past the transaction's fact bound go unrecorded.
        let room =
            (LIMITS.queues.journal_facts_per_transaction as usize).saturating_sub(facts.len());
        let mut writes = self.agent_writes(writes, room, now_millis).await;
        if facts.try_reserve(writes.len()).is_ok() {
            facts.append(&mut writes);
        }

        if matches!(mode, IngestMode::Immediate) {
            let mut durable = Vec::new();
            if durable.try_reserve_exact(facts.len()).is_err() {
                return self.fail_capacity(AdapterPumpError::BatchCapacity);
            }
            durable.extend(facts.into_iter().map(|fact| fact.event));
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
        if force || threshold {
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
