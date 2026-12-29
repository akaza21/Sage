use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, HarnessAdapter, ResourceMapper,
};
use sage_acp_protocol::intent::SafeResourceRef;
use sage_core::limits::LIMITS;

use super::{
    AdapterPump,
    batch_journal::AdapterBatchJournal,
    coalescer::NormalizedFact,
    error::{AdapterPumpError, NonfatalRefusal},
    events::DurableAdapterEvent,
    normalize::{
        control_critical, downgrade_preceding_file_change, file_pair_exceeds_diff_caps,
        validate_batch,
    },
};

mod harness_turn;
pub(crate) mod preamble;
mod request_deadlines;
mod teardown;
pub(crate) mod unadmittable;
use unadmittable::{
    DecodedStep, IngestFailure, StdoutRead, ingest_frame, route_unadmittable_envelope,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnRefusal {
    Report,
    Skip,
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn push_stdout_chunk(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let accepted = self.push_stdout_chunk_deferred(chunk, now_millis).await?;
        self.flush_pending().await?;
        Ok(accepted)
    }

    pub(crate) async fn push_stdout_chunk_deferred(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        self.read_stdout(StdoutRead::Chunk(chunk), now_millis, OnRefusal::Report)
            .await
    }

    pub(crate) async fn drain_stdout_deferred(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        self.read_stdout(StdoutRead::Buffered, now_millis, OnRefusal::Report)
            .await
    }

    pub(crate) async fn drain_stdout_after_config_rejection(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        self.read_stdout(StdoutRead::Buffered, now_millis, OnRefusal::Skip)
            .await
    }

    pub async fn finish_stdout_deferred(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let accepted = self
            .read_stdout(StdoutRead::End, now_millis, OnRefusal::Report)
            .await?
            || self.accept_unfinished_replies(now_millis).await?;
        if !self.decoder.has_pending_input() {
            self.flush_deferred().await?;
        }
        Ok(accepted)
    }

    async fn read_stdout(
        &mut self,
        read: StdoutRead<'_>,
        now_millis: i64,
        on_refusal: OnRefusal,
    ) -> Result<bool, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return match read {
                StdoutRead::Chunk(_) => Err(AdapterPumpError::Intent),
                StdoutRead::Buffered | StdoutRead::End => Ok(false),
            };
        }
        let frame = match DecodedStep::read(&mut self.decoder, read) {
            Ok(DecodedStep::None) => return Ok(false),
            Ok(DecodedStep::Frame(frame)) => frame,
            Ok(DecodedStep::Unadmittable(envelope)) => {
                match route_unadmittable_envelope(&mut self.adapter, *envelope) {
                    Ok(Some(batch)) => self.accept_batch(batch, now_millis).await?,
                    Ok(None) => {}
                    Err(failure) => return Err(self.fail_deferred(failure).await),
                }
                return Ok(true);
            }
            Err(failure) => return Err(self.fail_deferred(failure).await),
        };
        self.enforce_provisional_deadline(now_millis)?;
        if self.stdout_preamble.skips(&frame) {
            return Ok(true);
        }
        match ingest_frame(&mut self.adapter, &frame, &self.resources) {
            Ok(Some(batch)) => {
                self.refresh_provisional_deadline(now_millis);
                self.accept_ingested(batch, now_millis).await?;
            }
            Ok(None) => {}
            Err(IngestFailure::Frame(failure)) => return Err(self.fail_deferred(failure).await),
            Err(IngestFailure::Adapter(error)) => {
                self.accept_refusal(error, frame.len(), now_millis, on_refusal)
                    .await?;
            }
        }
        Ok(true)
    }

    async fn accept_refusal(
        &mut self,
        error: AdapterRuntimeError,
        source_bytes: usize,
        now_millis: i64,
        on_refusal: OnRefusal,
    ) -> Result<(), AdapterPumpError> {
        let Some(refusal) = NonfatalRefusal::from_adapter(&error) else {
            let _ = self.flush_pending().await;
            return Err(self.fail(error));
        };
        if on_refusal == OnRefusal::Skip {
            return Ok(());
        }
        self.flush_pending().await?;
        if refusal == NonfatalRefusal::SignIn {
            self.fail_turn_for_sign_in(now_millis, source_bytes).await?;
        }
        Err(refusal.into())
    }

    pub(crate) fn has_pending_stdout_input(&self) -> bool {
        !self.next_turn_started && self.decoder.has_pending_input()
    }

    pub(crate) fn awaits_rest_of_frame(&self) -> bool {
        !self.next_turn_started && !self.decoder.is_frame_aligned()
    }

    pub(crate) async fn flush_deferred_if_needed(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        self.enforce_provisional_deadline(now_millis)?;
        if self.pending.flush_needed(now_millis) {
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

    async fn accept_ingested(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        self.accept_batch(batch, now_millis).await?;
        loop {
            match self.adapter.held_batch() {
                Ok(Some(batch)) => self.accept_batch(batch, now_millis).await?,
                Ok(None) => return Ok(()),
                Err(error) => return Err(self.fail_deferred(error).await),
            }
        }
    }

    async fn accept_batch(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        for files in self.command_files(batch.events()).await {
            self.accept_events(files, now_millis).await?;
        }
        self.accept_events(batch, now_millis).await
    }

    async fn accept_events(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        let source_bytes = batch.actual_bytes();
        let (events, egress) = batch.into_parts();
        let collected = match validate_batch(&events, &egress, source_bytes) {
            Ok(()) => self.collect_facts(events, now_millis),
            Err(error) => Err(error),
        };
        let (mut facts, writes) = match collected {
            Ok(collected) => collected,
            Err(error) => return Err(self.fail_deferred(error).await),
        };
        let room =
            (LIMITS.queues.journal_facts_per_transaction as usize).saturating_sub(facts.len());
        facts.append(&mut self.agent_writes(writes, room, now_millis).await);

        let force = !egress.is_empty() || facts.iter().any(control_critical);
        if self.pending.would_exceed(&facts, source_bytes) && !self.pending.is_empty() {
            self.commit_pending(Vec::new()).await?;
        }
        if let Err(error) = self.pending.push(facts, source_bytes, now_millis) {
            return Err(self.fail(error));
        }
        if (force && (!self.pending.is_empty() || !egress.is_empty()))
            || self.pending.flush_needed(now_millis)
        {
            self.commit_pending(egress).await?;
        }
        Ok(())
    }

    fn collect_facts(
        &mut self,
        events: Vec<AdapterEvent>,
        now_millis: i64,
    ) -> Result<(Vec<NormalizedFact>, Vec<SafeResourceRef>), AdapterPumpError> {
        let mut terminal = self.terminal;
        let mut facts = Vec::with_capacity(events.len());
        let mut writes = Vec::new();
        for event in events {
            writes.extend(self.written_file(&event, terminal));
            if let AdapterEvent::TurnStarted { id } = &event {
                self.accept_turn_started(id, terminal)?;
                continue;
            }
            self.note_steer_response(&event);
            facts.append(&mut self.steered_facts(&event, now_millis, terminal)?);
            if let AdapterEvent::FilePair {
                id,
                external_item_id,
                old_text,
                new_text,
            } = &event
                && self.exact_turn(id)
                && terminal.is_none()
                && file_pair_exceeds_diff_caps(old_text, new_text)
                && downgrade_preceding_file_change(&mut facts, external_item_id)
            {
                continue;
            }
            if let Some(fact) = self.normalize(event, now_millis, terminal)? {
                if let DurableAdapterEvent::Turn { state, .. } = &fact.event
                    && state.is_terminal()
                {
                    terminal = Some(*state);
                }
                facts.push(fact);
            }
        }
        Ok((facts, writes))
    }

    async fn commit_pending(
        &mut self,
        mut egress: Vec<AdapterEgress>,
    ) -> Result<(), AdapterPumpError> {
        loop {
            let (durable, actual_bytes) = self.pending.take().map_err(|error| self.fail(error))?;
            let is_last = self.pending.is_empty();
            let replies = if is_last {
                std::mem::take(&mut egress)
            } else {
                Vec::new()
            };
            self.commit_and_egress(durable, actual_bytes, replies)
                .await?;
            if is_last {
                return Ok(());
            }
        }
    }
}
