use std::collections::HashSet;

use sage_acp_core::{
    AdapterBatch, AdapterEvent, Frame, FrameFailure, FrameFailureKind, HarnessAdapter,
    IncrementalFrameDecoder, ProjectionChangedV1, ResourceMapper,
};
use sage_acp_protocol::{
    contract::ProjectionRevision,
    intent::{ExternalId, session_event::PendingSessionEvents},
    lifecycle::TurnState,
};
use sage_acp_store::AdapterTurnCursor;

use crate::TurnNotice;

use super::{
    AdapterPump, CompletedPumpParts, PumpHandoff, STARTED_CHILD_TURNS, SessionPumpIntent,
    batch_journal::AdapterBatchJournal,
    egress::nothing_queued,
    error::{AdapterPumpError, NonfatalRefusal, TeardownReason},
    events::{DurableAdapterEvent, TurnScope},
    ingress::unadmittable::{
        DecodedStep, IngestFailure, StdoutRead, ingest_frame, route_unadmittable_envelope,
    },
    payload::hex,
};

mod harness_turn;
mod idle_child;
mod rebind;
pub(crate) use harness_turn::{JOINED_TURN_REFUSED, refused_turn_notice};
use idle_child::PendingIdleChildBatch;

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> CompletedPumpParts<A, J, R> {
    pub async fn accept_idle_stdout_chunk(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
        transport: &mut impl super::EgressTransport,
    ) -> Result<(), AdapterPumpError> {
        if self.turn_started {
            return Err(AdapterPumpError::Intent);
        }
        self.idle_decoder
            .set_envelope_spec(self.adapter.envelope_spec());
        self.read_idle_stdout(StdoutRead::Chunk(chunk), chunk.len(), now_millis, transport)
            .await
    }

    pub(super) async fn read_idle_stdout(
        &mut self,
        mut read: StdoutRead<'_>,
        chunk_bytes: usize,
        now_millis: i64,
        transport: &mut impl super::EgressTransport,
    ) -> Result<(), AdapterPumpError> {
        let mut refused = Ok(());
        let mut session_events = PendingSessionEvents::default();
        let mut child_batch = PendingIdleChildBatch::default();
        loop {
            match DecodedStep::read(&mut self.idle_decoder, read)? {
                DecodedStep::None => {}
                DecodedStep::Unadmittable(envelope) => {
                    if let Some(batch) = route_unadmittable_envelope(&mut self.adapter, *envelope)?
                    {
                        self.flush_idle_child_batch(&mut child_batch).await?;
                        let (_, egress) = batch.into_parts();
                        super::write_idle_egress(&mut self.adapter, egress, transport)?;
                    }
                }
                DecodedStep::Frame(frame) => {
                    match ingest_frame(&mut self.adapter, &frame, &self.resources) {
                        Ok(None) => {}
                        Ok(Some(batch)) => {
                            self.accept_idle_batch(
                                batch,
                                &frame,
                                &mut session_events,
                                &mut child_batch,
                                now_millis,
                                transport,
                            )
                            .await?;
                        }
                        Err(IngestFailure::Frame(failure)) => {
                            self.flush_idle_child_batch(&mut child_batch).await?;
                            return Err(failure.into());
                        }
                        Err(IngestFailure::Adapter(error)) => {
                            refused = Err(NonfatalRefusal::from_adapter(&error).ok_or(error)?);
                        }
                    }
                }
            }
            if self.turn_started || !self.idle_decoder.has_pending_input() {
                break;
            }
            read = StdoutRead::Buffered;
        }
        self.flush_idle_child_batch(&mut child_batch).await?;
        self.commit_session_events(session_events, chunk_bytes, now_millis)
            .await?;
        Ok(refused?)
    }

    async fn accept_idle_batch(
        &mut self,
        batch: AdapterBatch,
        frame: &Frame,
        session_events: &mut PendingSessionEvents,
        child_batch: &mut PendingIdleChildBatch,
        now_millis: i64,
        transport: &mut impl super::EgressTransport,
    ) -> Result<(), AdapterPumpError> {
        let (events, egress) = batch.into_parts();
        if egress.iter().any(|value| !value.token().idle_writable()) {
            return Err(FrameFailure::kind_only(FrameFailureKind::IdleEgress).into());
        }
        let frame_bytes = frame.len().max(1);
        for event in events {
            let (event, payload_bytes, notice) = match event {
                AdapterEvent::ChildLiveItem {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                } => {
                    let measured = super::payload::payload_measure(&payload)?;
                    let notice = self.child_item_notice(&child_turn_id);
                    let event = DurableAdapterEvent::ChildLiveItem {
                        scope: self.last_turn_scope(),
                        child_thread_id,
                        child_turn_id,
                        item_id,
                        role,
                        lifecycle,
                        tool_state,
                        payload,
                        payload_digest: measured.digest,
                        now_millis,
                    };
                    (event, measured.bytes, notice)
                }
                AdapterEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                } => {
                    let event = DurableAdapterEvent::ChildTurnStatus {
                        scope: self.last_turn_scope(),
                        child_thread_id,
                        child_turn_id,
                        status,
                        now_millis,
                    };
                    (event, 64, TurnNotice::Possible)
                }
                AdapterEvent::Session { id, event } => {
                    if self.session_intent.owns(&id) {
                        session_events.push(event);
                    }
                    continue;
                }
                AdapterEvent::TurnStarted { id } if self.session_intent.owns(&id) => {
                    self.turn_started = true;
                    continue;
                }
                AdapterEvent::IgnoredLate
                | AdapterEvent::IgnoredDuplicate
                | AdapterEvent::Absorbed => continue,
                _ => {
                    self.flush_idle_child_batch(child_batch).await?;
                    let note = self.adapter.frame_rejection_note();
                    return Err(FrameFailure::from_adapter(frame, note).into());
                }
            };
            if child_batch.would_exceed(&event, payload_bytes, frame_bytes) {
                self.flush_idle_child_batch(child_batch).await?;
            }
            child_batch.push(event, payload_bytes, frame_bytes, notice);
        }
        if !egress.is_empty() {
            self.flush_idle_child_batch(child_batch).await?;
        }
        super::write_idle_egress(&mut self.adapter, egress, transport)
    }

    async fn flush_idle_child_batch(
        &mut self,
        child_batch: &mut PendingIdleChildBatch,
    ) -> Result<(), AdapterPumpError> {
        let Some((events, actual_bytes, notice)) = child_batch.take() else {
            return Ok(());
        };
        let receipt = self.journal.commit(events, actual_bytes.max(1)).await?;
        if let Some(epoch) = receipt.child_projection_epoch {
            self.publish(receipt.projection_revision, epoch, notice);
        }
        Ok(())
    }

    fn last_turn_scope(&self) -> TurnScope {
        TurnScope {
            owner: self.session_intent.owner.clone(),
            turn_id: self.terminal_cursor.turn_id().clone(),
            binding_digest: hex(&self.session_intent.binding_digest),
        }
    }

    async fn commit_session_events(
        &mut self,
        mut events: PendingSessionEvents,
        chunk_bytes: usize,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        let events = events.take();
        if events.is_empty() {
            return Ok(());
        }
        let scope = self.session_intent.session_scope();
        let facts = events
            .into_iter()
            .map(|event| {
                super::normalize::session_fact(scope.clone(), event, now_millis)
                    .map(|fact| fact.event)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let receipt = self.journal.commit(facts, chunk_bytes.max(1)).await?;
        if receipt.applied() {
            self.publish(receipt.projection_revision, 0, TurnNotice::None);
        }
        Ok(())
    }

    fn child_item_notice(&mut self, child_turn: &ExternalId) -> TurnNotice {
        if self.started_child_turns.contains(child_turn) {
            return TurnNotice::None;
        }
        if self.started_child_turns.len() == STARTED_CHILD_TURNS {
            self.started_child_turns.clear();
        }
        self.started_child_turns.insert(child_turn.clone());
        TurnNotice::Possible
    }

    fn publish(
        &self,
        projection_revision: ProjectionRevision,
        child_projection_epoch: u64,
        turn_notice: TurnNotice,
    ) {
        let owner = &self.session_intent.owner;
        let _ = self.publisher.publish_committed_with(
            ProjectionChangedV1 {
                child_projection_epoch,
                ..ProjectionChangedV1::for_owner(owner, projection_revision)
            },
            turn_notice,
        );
    }

    pub(crate) fn ready_to_bind(&self) -> bool {
        self.idle_decoder.is_frame_aligned() || self.adapter.native_rpc_pending()
    }
    pub(crate) fn terminal_cursor(&self) -> &AdapterTurnCursor {
        &self.terminal_cursor
    }
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(crate) fn restore_decoder(&mut self, mut decoder: IncrementalFrameDecoder) {
        decoder.set_envelope_spec(self.adapter.envelope_spec());
        self.decoder = decoder;
    }
    pub(crate) fn queued_stdout_repeats_terminal(&self, chunks: &[Vec<u8>]) -> bool {
        let mut decoder = IncrementalFrameDecoder::with_envelope_spec(self.adapter.envelope_spec());
        let mut frames = Vec::new();
        for chunk in chunks {
            let mut read = StdoutRead::Chunk(chunk);
            loop {
                match DecodedStep::read(&mut decoder, read) {
                    Ok(DecodedStep::Frame(frame))
                        if self.adapter.validate_ingress(&frame).is_ok() =>
                    {
                        frames.push(frame);
                    }
                    Ok(DecodedStep::None) => {}
                    Ok(_) | Err(_) => return false,
                }
                if !decoder.has_pending_input() {
                    break;
                }
                read = StdoutRead::Buffered;
            }
        }
        decoder.is_frame_aligned()
            && (frames.is_empty()
                || self
                    .adapter
                    .frames_repeat_terminal(&frames, &self.resources))
    }

    pub fn completed_turn_ready(&self) -> bool {
        !self.teardown
            && !self.projection_recovery_required
            && self.terminal.is_some()
            && self.pending.is_empty()
            && self.pending_permissions.is_empty()
            && (self.decoder.is_frame_aligned() || self.next_turn_started)
            && nothing_queued(&self.egress)
    }

    pub fn try_into_completed_parts(mut self) -> PumpHandoff<CompletedPumpParts<A, J, R>, Self> {
        let ready = self.completed_turn_ready();
        let Some(terminal_cursor) = self.durable_turn_cursor.clone().filter(|_| ready) else {
            let error = AdapterPumpError::TeardownRequired(TeardownReason::CompletionNotReady);
            return Err(Box::new((self, error)));
        };
        self.foreground.take();
        if terminal_cursor.state() == TurnState::Completed {
            self.adapter.title_completed(&self.intent);
        }
        let session_intent = SessionPumpIntent {
            binding_digest: self.intent.binding_digest,
            owner: self.intent.owner,
            external_session_id: self.intent.external_session_id,
        };
        Ok(CompletedPumpParts {
            adapter: self.adapter,
            journal: self.journal,
            resources: self.resources,
            publisher: self.publisher,
            session_intent,
            terminal_cursor,
            next_synthetic_item: self.next_synthetic_item,
            idle_decoder: self.decoder,
            turn_started: self.next_turn_started,
            started_child_turns: HashSet::new(),
        })
    }
}
