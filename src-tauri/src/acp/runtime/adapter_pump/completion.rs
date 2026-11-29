use super::*;
use sage_acp_protocol::intent::session_event::PendingSessionEvents;

mod harness_turn;
pub(crate) use harness_turn::{JOINED_TURN_REFUSED, REVIEW_ACCESS_REFUSED, refused_turn_notice};

pub(crate) struct CompletedPumpParts<A, J, R> {
    pub(super) adapter: A,
    pub(super) journal: J,
    resources: R,
    publisher: Arc<dyn ProjectionPublisher>,
    session_intent: SessionPumpIntent,
    terminal_cursor: AdapterTurnCursor,
    next_synthetic_item: u64,
    pub(super) idle_decoder: IncrementalFrameDecoder,
    /// The harness started a Turn on its own; the stdout after the frame
    /// that started it waits in `idle_decoder` until that Turn is open.
    pub(super) turn_started: bool,
}

type PumpHandoff<T, P> = Result<T, Box<(P, AdapterPumpError)>>;

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> CompletedPumpParts<A, J, R> {
    /// At most four auxiliary slots; foreground work interrupts before writing its prompt.
    pub(crate) fn poll_title(
        &mut self,
        cancel: bool,
        transport: &mut impl super::EgressTransport,
    ) -> Result<bool, crate::acp::runtime::HostError> {
        super::session_config::poll_title(&mut self.adapter, cancel, transport)
    }
    pub(crate) fn validate_command_prompt(
        &self,
        prompt: &crate::acp::transcript_quote::Prompt,
        access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<(), crate::acp::runtime::HostError> {
        if let Some(refusal) = self.adapter.prompt_refusal(prompt, access) {
            return Err(crate::acp::runtime::HostError::PromptRefused(refusal));
        }
        if let Some(revision) = prompt.command_revision {
            self.adapter
                .available_commands()
                .validate(revision, prompt.as_str())
                .map_err(|_| crate::acp::runtime::HostError::Intent)?;
        }
        Ok(())
    }

    pub(crate) async fn accept_idle_stdout_chunk(
        &mut self,
        chunk: &[u8],
        now_millis: i64,
        transport: &mut impl super::EgressTransport,
    ) -> Result<(), AdapterPumpError> {
        if self.turn_started {
            return Err(AdapterPumpError::Intent);
        }
        if self.adapter.child_read_pending() {
            self.idle_decoder.enable_recoverable_oversize();
        } else {
            self.idle_decoder.disable_recoverable_oversize();
        }
        // Between turns the skip follows the adapter again, so a read sent
        // after the turn cannot have its oversized answer dropped.
        self.idle_decoder
            .set_oversize_skip(self.adapter.skips_oversize_frames());
        let frame = self.idle_decoder.push_chunk(chunk).map_err(|error| {
            let method = self
                .idle_decoder
                .take_rejected_method()
                .or_else(|| crate::acp::transport::extract_wire_tag(chunk));
            AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                error, method,
            ))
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
        // Session events in one chunk coalesce into one commit and at most
        // one projection notice, so a burst of progress costs one write.
        let mut session_events = PendingSessionEvents::default();
        loop {
            if let Some(id) = self.idle_decoder.take_oversize_id() {
                self.adapter.accept_oversized_response(id).map_err(|_| {
                    AdapterPumpError::Frame(crate::acp::transport::FrameFailure::kind_only(
                        crate::acp::transport::FrameFailureKind::OversizedAnswer,
                    ))
                })?;
                if !self.adapter.child_read_pending() {
                    self.idle_decoder.disable_recoverable_oversize();
                }
            }
            if let Some(current) = frame {
                let batch = match self.adapter.validate_ingress(&current) {
                    Ok(()) => self.adapter.ingest(&current, &self.resources),
                    Err(structural_error) => match self.adapter.recover_structural_frame(
                        &current,
                        structural_error,
                        &self.resources,
                    ) {
                        Ok(batch) => Ok(batch),
                        Err(_) => {
                            return Err(AdapterPumpError::Frame(
                                crate::acp::transport::FrameFailure::from_structure(
                                    structural_error,
                                    &current,
                                    self.adapter.frame_rejection_note(),
                                ),
                            ));
                        }
                    },
                };
                match batch {
                    Ok(batch) => {
                        let (events, egress) = batch.into_parts();
                        if egress.iter().any(|value| !value.token().idle_writable()) {
                            return Err(AdapterPumpError::Frame(
                                crate::acp::transport::FrameFailure::kind_only(
                                    crate::acp::transport::FrameFailureKind::IdleEgress,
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
                                    self.publish_child_epoch(&receipt);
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
                                    self.publish_child_epoch(&receipt);
                                }
                                AdapterEvent::Session { id, event } => {
                                    // A foreign identity is dropped, as the Turn pump drops it.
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
                                        crate::acp::transport::FrameFailure::from_adapter(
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
                            crate::acp::transport::FrameFailure::from_adapter(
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
                AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                    error, method,
                ))
            })?;
        }
        self.commit_session_events(session_events, chunk_bytes, now_millis)
            .await?;
        nonfatal_refusal.map_or(Ok(()), Err)
    }

    /// Commits the session-scoped facts that arrived after the Turn terminal.
    /// The same exact-session rule as the Turn pump applies; a foreign
    /// identity is dropped, as the Turn pump drops it.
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
            .publish_committed(crate::acp::ipc::ProjectionChangedV1 {
                project_id: self.session_intent.project_id.clone(),
                chat_id: self.session_intent.chat_id.clone(),
                session_id: self.session_intent.session_id.clone(),
                projection_revision: receipt.projection_revision,
                child_projection_epoch: 0,
            });
        Ok(())
    }

    /// Publishes an idle child change through the projection-changed event.
    /// Only the child epoch moves; the projection revision is unchanged, so
    /// a user action keyed to it stays current. A dropped notice is
    /// recovered by the next page load, which carries the epoch.
    fn publish_child_epoch(&self, receipt: &super::JournalReceipt) {
        let Some(child_projection_epoch) = receipt.child_projection_epoch else {
            return;
        };
        let _ = self
            .publisher
            .publish_committed(crate::acp::ipc::ProjectionChangedV1 {
                project_id: self.session_intent.project_id.clone(),
                chat_id: self.session_intent.chat_id.clone(),
                session_id: self.session_intent.session_id.clone(),
                projection_revision: receipt.projection_revision,
                child_projection_epoch,
            });
    }

    pub(crate) fn idle_frame_aligned(&self) -> bool {
        self.idle_decoder.is_frame_aligned()
    }
    pub(crate) fn terminal_cursor(&self) -> &AdapterTurnCursor {
        &self.terminal_cursor
    }

    pub(crate) fn write_close_session(&mut self, transport: &mut impl super::EgressTransport) {
        let Ok(egress) = self.adapter.command(AdapterCommand::CloseSession) else {
            return;
        };
        let resolution = EgressResolution::from(transport.write(egress.frame()));
        let _ = self.adapter.resolve_egress(egress.into_token(), resolution);
    }

    pub(crate) fn bind_turn(
        self,
        active_turn: ActiveTurnIntent,
    ) -> PumpHandoff<AdapterPump<A, J, R>, Self> {
        if self.turn_started
            || !self.idle_decoder.is_frame_aligned()
            || self.adapter.config_pending()
        {
            return Err(Box::new((self, AdapterPumpError::Intent)));
        }
        self.rebind(active_turn)
    }

    pub(super) fn rebind(
        self,
        active_turn: ActiveTurnIntent,
    ) -> PumpHandoff<AdapterPump<A, J, R>, Self> {
        let intent = self.session_intent.clone().bind_turn(active_turn);
        let admission = match AdapterPump::<A, J, R>::admit(&intent) {
            Ok(admission) => admission,
            Err(error) => return Err(Box::new((self, error))),
        };
        let journal = match self.journal.try_rebind(intent.clone()) {
            Ok(journal) => journal,
            Err((journal, error)) => {
                return Err(Box::new((
                    Self {
                        journal,
                        adapter: self.adapter,
                        resources: self.resources,
                        publisher: self.publisher,
                        session_intent: self.session_intent,
                        terminal_cursor: self.terminal_cursor,
                        next_synthetic_item: self.next_synthetic_item,
                        idle_decoder: self.idle_decoder,
                        turn_started: self.turn_started,
                    },
                    AdapterPumpError::Journal(error),
                )));
            }
        };
        let next_synthetic_item = self.next_synthetic_item;
        let mut pump = AdapterPump::from_admission(
            self.adapter,
            journal,
            self.resources,
            self.publisher,
            intent,
            admission,
        );
        pump.next_synthetic_item = next_synthetic_item;
        pump.decoder_frame_aligned = self.idle_decoder.is_frame_aligned();
        pump.decoder = self.idle_decoder;
        Ok(pump)
    }
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(crate) fn restore_decoder(&mut self, decoder: IncrementalFrameDecoder) {
        self.decoder_frame_aligned = decoder.is_frame_aligned();
        self.decoder = decoder;
    }
    /// Stdout still queued behind a durable terminal may cross the reusable
    /// handoff only when the adapter proves every frame in it, read in order
    /// as idle ingestion would, repeats that terminal and changes nothing.
    /// Unknown frames, a frame error, or bytes left mid-frame keep the Turn
    /// active so it reads them itself.
    pub(crate) fn queued_stdout_repeats_terminal(&self, chunks: &[Vec<u8>]) -> bool {
        let mut decoder = IncrementalFrameDecoder::new();
        let mut frames = Vec::new();
        for chunk in chunks {
            let mut frame = match decoder.push_chunk(chunk) {
                Ok(frame) => frame,
                Err(_) => return false,
            };
            loop {
                // The same structural check idle ingestion applies first: a
                // frame it would discard is never a proven duplicate.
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

    pub(crate) fn completed_turn_ready(&self) -> bool {
        let data_empty = self.egress.data_usage().0 == 0;
        let control_empty = self.egress.control_usage().0 == 0;
        !self.teardown
            && !self.projection_recovery_required
            && self.terminal.is_some()
            && self.pending.is_empty()
            && self.pending_permissions.is_empty()
            && (self.decoder_frame_aligned || self.next_turn_started)
            && data_empty
            && control_empty
    }

    /// Hands the sequential session-owned resources back only after the exact
    /// Turn terminal is durable and every stream/queue boundary is quiescent.
    pub(crate) fn try_into_completed_parts(
        mut self,
    ) -> PumpHandoff<CompletedPumpParts<A, J, R>, Self> {
        if !self.completed_turn_ready() {
            return Err(Box::new((self, AdapterPumpError::TeardownRequired)));
        }
        let Some(terminal_cursor) = self.durable_turn_cursor.clone() else {
            return Err(Box::new((self, AdapterPumpError::TeardownRequired)));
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
        })
    }
}
