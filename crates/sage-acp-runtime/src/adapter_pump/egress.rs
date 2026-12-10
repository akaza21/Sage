use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution, EgressTransport,
    FrameWriteOutcome, HarnessAdapter, ReservedQueue, ResourceMapper,
};
use sage_acp_protocol::contract::RequiredText;
use sage_core::limits::LIMITS;

use super::{
    AdapterPump, FlushDisposition, QueueDisposition,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::{AdapterPumpError, TeardownReason},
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
            .with_reply_lane(
                sage_core::limits::REPLY_LANE_FRAMES,
                sage_core::limits::REPLY_LANE_BYTES,
                sage_core::limits::REPLY_ITEM_BYTES,
                sage_core::limits::REPLY_ERROR_SLOTS,
                sage_core::limits::ERROR_REPLY_MAX_BYTES,
            )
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
                .map_err(|_| {
                    AdapterPumpError::TeardownRequired(TeardownReason::MandatoryCommitFailed)
                })?;
        }
        adapter
            .resolve_egress(value.token().clone(), EgressResolution::Queued)
            .map_err(|_| {
                AdapterPumpError::TeardownRequired(TeardownReason::EgressResolutionFailed)
            })?;
        let is_reply = value.token().is_reply();
        let resolution = EgressResolution::from(transport.write(value.frame()));
        let result = adapter.resolve_egress(value.into_token(), resolution);
        if result.is_err() {
            return Err(AdapterPumpError::TeardownRequired(if is_reply {
                TeardownReason::ReplyUndeliverable
            } else {
                TeardownReason::IdleEgressFailed
            }));
        }
        if resolution != EgressResolution::Written
            && !(is_reply && resolution == EgressResolution::WriteZeroBytes)
        {
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::IdleEgressFailed,
            ));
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
        let is_reply = egress.token().is_reply();
        let result = self.adapter.resolve_egress(egress.into_token(), resolution);
        let delivery_unknown = disposition == FlushDisposition::DeliveryUnknown;
        if delivery_unknown || (mandatory && disposition != FlushDisposition::Written) {
            self.teardown = true;
        }
        if delivery_unknown && is_reply {
            return Ok(disposition);
        }
        if result.is_err() {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(if is_reply {
                TeardownReason::ReplyUndeliverable
            } else {
                TeardownReason::EgressResolutionFailed
            }));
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
            Err(AdapterPumpError::TeardownRequired(
                TeardownReason::MandatoryEgressFailed,
            ))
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
            .ok_or(AdapterPumpError::TeardownRequired(
                TeardownReason::PermissionStateMismatch,
            ))?;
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
            Err(PumpJournalError::Rejected(reason)) => {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired(
                    TeardownReason::JournalRejected(reason),
                ));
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
        if token.is_reply() {
            return self.enqueue_reply(value, token);
        }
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
        if let Err(queue_error) = result {
            tracing::warn!(
                ?queue_error,
                is_control = control,
                bytes,
                "adapter pump egress queue rejected frame"
            );
            let resolved = self
                .adapter
                .resolve_egress(token, EgressResolution::QueueRejected);
            if mandatory || resolved.is_err() {
                self.teardown = true;
                return Err(AdapterPumpError::TeardownRequired(if mandatory {
                    TeardownReason::MandatoryEgressFailed
                } else {
                    TeardownReason::EgressResolutionFailed
                }));
            }
            return Err(AdapterPumpError::Backpressure);
        }
        if self
            .adapter
            .resolve_egress(token, EgressResolution::Queued)
            .is_err()
        {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::EgressResolutionFailed,
            ));
        }
        Ok(QueueDisposition::Queued)
    }

    fn enqueue_reply(
        &mut self,
        value: AdapterEgress,
        token: sage_acp_core::EgressToken,
    ) -> Result<QueueDisposition, AdapterPumpError> {
        let bytes = value.frame().wire_len();
        let reply_kind = token.reply_kind().map_or("unknown", |kind| kind.as_str());
        let mut slot = Some(value);
        let is_small_rejected = token.reply_kind()
            == Some(sage_acp_core::HarnessReplyKind::Rejected)
            && bytes <= sage_core::limits::ERROR_REPLY_MAX_BYTES;
        let result = if is_small_rejected {
            self.egress
                .try_push_reply_error_with(bytes, || slot.take().expect("reply slot"))
        } else {
            self.egress
                .try_push_reply_with(bytes, || slot.take().expect("reply slot"))
        };
        if let Err(queue_error) = result {
            tracing::warn!(
                ?queue_error,
                reply_kind,
                bytes,
                "reply lane rejected harness reply; attempting bounded error downgrade"
            );
            let _ = self
                .adapter
                .resolve_egress(token.clone(), EgressResolution::QueueRejected);
            let rejected = slot.expect("rejected reply preserved");
            if !is_small_rejected
                && let Some(downgraded) = self.adapter.downgrade_reply(rejected.frame(), &token)
            {
                let err_token = downgraded.token().clone();
                let err_bytes = downgraded.frame().wire_len();
                if self
                    .egress
                    .try_push_reply_error_with(err_bytes, || downgraded)
                    .is_ok()
                {
                    let _ = self
                        .adapter
                        .resolve_egress(err_token, EgressResolution::Queued);
                    return Ok(QueueDisposition::Queued);
                }
            }
            return Err(AdapterPumpError::Backpressure);
        }
        if self
            .adapter
            .resolve_egress(token, EgressResolution::Queued)
            .is_err()
        {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::ReplyUndeliverable,
            ));
        }
        Ok(QueueDisposition::Queued)
    }
}
