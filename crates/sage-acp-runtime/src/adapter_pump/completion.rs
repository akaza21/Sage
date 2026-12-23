use std::collections::HashSet;

use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, EgressTransport, Frame, HarnessAdapter,
    IncrementalFrameDecoder, ResourceMapper,
};
use sage_acp_protocol::{
    intent::{ExternalId, session_event::PendingSessionEvents},
    lifecycle::TurnState,
};
use sage_acp_store::AdapterTurnCursor;

use crate::TurnNotice;

use super::{
    AdapterPump, CompletedPumpParts, PumpHandoff, STARTED_CHILD_TURNS, SessionPumpIntent,
    batch_journal::AdapterBatchJournal,
    error::{AdapterPumpError, NonfatalRefusal},
    events::{DurableAdapterEvent, TurnScope},
    payload::hex,
    session_config::poll_title,
};

mod harness_turn;
mod rebind;
pub(crate) use harness_turn::{JOINED_TURN_REFUSED, refused_turn_notice};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> CompletedPumpParts<A, J, R> {
    pub(crate) fn poll_title(
        &mut self,
        cancel: bool,
        transport: &mut impl EgressTransport,
    ) -> Result<bool, crate::HostError> {
        poll_title(&mut self.adapter, cancel, transport)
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
        let frame = self.idle_decoder.push_chunk(chunk).map_err(|error| {
            let method = self
                .idle_decoder
                .take_rejected_method()
                .or_else(|| sage_acp_core::extract_wire_tag(chunk));
            AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
        })?;
        self.read_idle_frames(frame, chunk.len(), now_millis, transport)
            .await
    }

    pub(super) async fn read_idle_frames(
        &mut self,
        mut frame: Option<Frame>,
        chunk_bytes: usize,
        now_millis: i64,
        transport: &mut impl super::EgressTransport,
    ) -> Result<(), AdapterPumpError> {
        let mut nonfatal_refusal = None;
        let mut session_events = PendingSessionEvents::default();
        loop {
            if let Some(envelope) = self.idle_decoder.take_unadmittable()
                && let Some(batch) = super::ingress::unadmittable::route_unadmittable_envelope(
                    &mut self.adapter,
                    envelope,
                )
                .map_err(AdapterPumpError::Frame)?
            {
                let (_, egress) = batch.into_parts();
                super::write_idle_egress(&mut self.adapter, egress, transport)?;
            }
            if let Some(current) = frame {
                let batch = match self.adapter.decode_ingress(&current) {
                    Ok(decoded) => self
                        .adapter
                        .ingest_decoded(&current, decoded, &self.resources)
                        .map(Some),
                    Err(structural_error) => {
                        match super::ingress::unadmittable::recover_or_route_dense_frame(
                            &mut self.adapter,
                            &current,
                            structural_error,
                            &self.resources,
                        ) {
                            Ok(batch) => Ok(batch),
                            Err(failure) => return Err(AdapterPumpError::Frame(failure)),
                        }
                    }
                };
                match batch {
                    Ok(None) => {}
                    Ok(Some(batch)) => {
                        let (events, egress) = batch.into_parts();
                        if egress.iter().any(|value| !value.token().idle_writable()) {
                            return Err(AdapterPumpError::Frame(
                                sage_acp_core::FrameFailure::kind_only(
                                    sage_acp_core::FrameFailureKind::IdleEgress,
                                ),
                            ));
                        }
                        for event in events {
                            match event {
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
                                    let scope = TurnScope {
                                        project_id: self.session_intent.project_id.clone(),
                                        chat_id: self.session_intent.chat_id.clone(),
                                        session_id: self.session_intent.session_id.clone(),
                                        runtime_epoch: self.session_intent.runtime_epoch,
                                        turn_id: self.terminal_cursor.turn_id().clone(),
                                        binding_digest: hex(&self.session_intent.binding_digest),
                                    };
                                    let receipt = self
                                        .journal
                                        .commit(
                                            vec![DurableAdapterEvent::ChildLiveItem {
                                                scope,
                                                child_thread_id,
                                                child_turn_id,
                                                item_id,
                                                role,
                                                lifecycle,
                                                tool_state,
                                                payload,
                                                payload_digest: measured.digest,
                                                now_millis,
                                            }],
                                            current.len().max(1),
                                        )
                                        .await
                                        .map_err(AdapterPumpError::Journal)?;
                                    self.publish_child_epoch(&receipt, notice);
                                }
                                AdapterEvent::ChildTurnStatus {
                                    child_thread_id,
                                    child_turn_id,
                                    status,
                                } => {
                                    let scope = TurnScope {
                                        project_id: self.session_intent.project_id.clone(),
                                        chat_id: self.session_intent.chat_id.clone(),
                                        session_id: self.session_intent.session_id.clone(),
                                        runtime_epoch: self.session_intent.runtime_epoch,
                                        turn_id: self.terminal_cursor.turn_id().clone(),
                                        binding_digest: hex(&self.session_intent.binding_digest),
                                    };
                                    let receipt = self
                                        .journal
                                        .commit(
                                            vec![DurableAdapterEvent::ChildTurnStatus {
                                                scope,
                                                child_thread_id,
                                                child_turn_id,
                                                status,
                                                now_millis,
                                            }],
                                            current.len().max(1),
                                        )
                                        .await
                                        .map_err(AdapterPumpError::Journal)?;
                                    self.publish_child_epoch(&receipt, TurnNotice::Possible);
                                }
                                AdapterEvent::Session { id, event } => {
                                    if self.session_intent.owns(&id) {
                                        session_events.push(event);
                                    }
                                }
                                AdapterEvent::TurnStarted { id }
                                    if self.session_intent.owns(&id) =>
                                {
                                    self.turn_started = true;
                                }
                                AdapterEvent::IgnoredLate
                                | AdapterEvent::IgnoredDuplicate
                                | AdapterEvent::Absorbed => {}
                                _ => {
                                    return Err(AdapterPumpError::Frame(
                                        sage_acp_core::FrameFailure::from_adapter(
                                            &current,
                                            self.adapter.frame_rejection_note(),
                                        ),
                                    ));
                                }
                            }
                        }
                        super::write_idle_egress(&mut self.adapter, egress, transport)?;
                    }
                    Err(error) if let Some(refusal) = NonfatalRefusal::from_adapter(&error) => {
                        nonfatal_refusal = Some(refusal.into());
                    }
                    Err(AdapterRuntimeError::Frame) => {
                        return Err(AdapterPumpError::Frame(
                            sage_acp_core::FrameFailure::from_adapter(
                                &current,
                                self.adapter.frame_rejection_note(),
                            ),
                        ));
                    }
                    Err(error) => return Err(AdapterPumpError::Adapter(error)),
                }
            }
            if self.turn_started || !self.idle_decoder.has_pending_input() {
                break;
            }
            frame = self.idle_decoder.drain_pending().map_err(|error| {
                let method = self.idle_decoder.take_rejected_method();
                AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
            })?;
        }
        self.commit_session_events(session_events, chunk_bytes, now_millis)
            .await?;
        nonfatal_refusal.map_or(Ok(()), Err)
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
        let receipt = self
            .journal
            .commit(facts, chunk_bytes.max(1))
            .await
            .map_err(AdapterPumpError::Journal)?;
        if !receipt.applied() {
            return Ok(());
        }
        let _ = self
            .publisher
            .publish_committed(sage_acp_core::ProjectionChangedV1 {
                project_id: self.session_intent.project_id.clone(),
                chat_id: self.session_intent.chat_id.clone(),
                session_id: self.session_intent.session_id.clone(),
                projection_revision: receipt.projection_revision,
                child_projection_epoch: 0,
            });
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

    fn publish_child_epoch(&self, receipt: &super::JournalReceipt, turn_notice: TurnNotice) {
        let Some(child_projection_epoch) = receipt.child_projection_epoch else {
            return;
        };
        let _ = self.publisher.publish_committed_with(
            sage_acp_core::ProjectionChangedV1 {
                project_id: self.session_intent.project_id.clone(),
                chat_id: self.session_intent.chat_id.clone(),
                session_id: self.session_intent.session_id.clone(),
                projection_revision: receipt.projection_revision,
                child_projection_epoch,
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
        self.decoder_frame_aligned = decoder.is_frame_aligned();
        self.decoder = decoder;
    }
    pub(crate) fn queued_stdout_repeats_terminal(&self, chunks: &[Vec<u8>]) -> bool {
        let mut decoder = IncrementalFrameDecoder::with_envelope_spec(self.adapter.envelope_spec());
        let mut frames = Vec::new();
        for chunk in chunks {
            let mut frame = match decoder.push_chunk(chunk) {
                Ok(frame) => frame,
                Err(_) => return false,
            };
            loop {
                if let Some(frame) = frame {
                    if self.adapter.validate_ingress(&frame).is_err() {
                        return false;
                    }
                    frames.push(frame);
                }
                if !decoder.has_pending_input() {
                    break;
                }
                frame = match decoder.drain_pending() {
                    Ok(frame) => frame,
                    Err(_) => return false,
                };
            }
        }
        decoder.is_frame_aligned()
            && (frames.is_empty()
                || self
                    .adapter
                    .frames_repeat_terminal(&frames, &self.resources))
    }

    pub fn completed_turn_ready(&self) -> bool {
        let data_empty = self.egress.data_usage().0 == 0;
        let control_empty = self.egress.control_usage().0 == 0;
        let reply_empty = self.egress.reply_usage().0 == 0;
        !self.teardown
            && !self.projection_recovery_required
            && self.terminal.is_some()
            && self.pending.is_empty()
            && self.pending_permissions.is_empty()
            && (self.decoder_frame_aligned || self.next_turn_started)
            && data_empty
            && control_empty
            && reply_empty
    }

    pub fn try_into_completed_parts(mut self) -> PumpHandoff<CompletedPumpParts<A, J, R>, Self> {
        if !self.completed_turn_ready() {
            return Err(Box::new((
                self,
                AdapterPumpError::TeardownRequired(
                    super::error::TeardownReason::CompletionNotReady,
                ),
            )));
        }
        let Some(terminal_cursor) = self.durable_turn_cursor.clone() else {
            return Err(Box::new((
                self,
                AdapterPumpError::TeardownRequired(
                    super::error::TeardownReason::CompletionNotReady,
                ),
            )));
        };
        self.foreground.take();
        if terminal_cursor.state() == TurnState::Completed {
            self.adapter.title_completed(&self.intent);
        }
        let session_intent = SessionPumpIntent {
            binding_digest: self.intent.binding_digest,
            project_id: self.intent.project_id,
            chat_id: self.intent.chat_id,
            session_id: self.intent.session_id,
            external_session_id: self.intent.external_session_id,
            runtime_epoch: self.intent.runtime_epoch,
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
