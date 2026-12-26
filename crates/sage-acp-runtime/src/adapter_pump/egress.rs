use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution, EgressTransport,
    HarnessAdapter, HarnessReplyKind, ReservedQueue, ResourceMapper,
};
use sage_acp_protocol::contract::RequiredText;
use sage_core::limits::{ERROR_REPLY_MAX_BYTES, LIMITS};

use super::{
    AdapterPump, FlushDisposition, QueueDisposition,
    batch_journal::AdapterBatchJournal,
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
        with_reply_lane(queue)
            .with_prompt_reserve(sage_core::limits::PROMPT_EGRESS_RESERVE_BYTES)
            .with_control_reserve(cancelled_permissions)
    })
    .map_err(|_| AdapterPumpError::Backpressure)
}

pub(crate) fn with_reply_lane(queue: ReservedQueue<AdapterEgress>) -> ReservedQueue<AdapterEgress> {
    queue.with_reply_lane(
        sage_core::limits::REPLY_LANE_FRAMES,
        sage_core::limits::REPLY_LANE_BYTES,
        sage_core::limits::REPLY_ITEM_BYTES,
        sage_core::limits::REPLY_ERROR_SLOTS,
        ERROR_REPLY_MAX_BYTES,
    )
}

pub(crate) fn nothing_queued(queue: &ReservedQueue<AdapterEgress>) -> bool {
    queue.data_usage().0 == 0 && queue.control_usage().0 == 0 && queue.reply_usage().0 == 0
}

pub(crate) enum ReplyRefused {
    QueueFull,
    Unresolved,
}

/// Queues an answer to the harness. One that does not fit is sent as a short
/// error instead, so the harness is not left waiting.
pub(crate) fn queue_reply(
    adapter: &mut impl HarnessAdapter,
    queue: &mut ReservedQueue<AdapterEgress>,
    value: AdapterEgress,
) -> Result<(), ReplyRefused> {
    let token = value.token().clone();
    let bytes = value.frame().wire_len();
    let short_error =
        token.reply_kind() == Some(HarnessReplyKind::Rejected) && bytes <= ERROR_REPLY_MAX_BYTES;
    let mut slot = Some(value);
    let take = || {
        slot.take()
            .expect("the queue builds an accepted reply once")
    };
    let queued = if short_error {
        queue.try_push_reply_error_with(bytes, take)
    } else {
        queue.try_push_reply_with(bytes, take)
    };
    let Err(queue_error) = queued else {
        return adapter
            .resolve_egress(token, EgressResolution::Queued)
            .map_err(|_| ReplyRefused::Unresolved);
    };
    tracing::warn!(
        ?queue_error,
        reply_kind = token.reply_kind().map_or("unknown", |kind| kind.as_str()),
        bytes,
        "reply lane rejected harness reply; attempting bounded error downgrade"
    );
    let _ = adapter.resolve_egress(token.clone(), EgressResolution::QueueRejected);
    let error = slot
        .filter(|_| !short_error)
        .and_then(|rejected| adapter.downgrade_reply(rejected.frame(), &token))
        .ok_or(ReplyRefused::QueueFull)?;
    let token = error.token().clone();
    queue
        .try_push_reply_error_with(error.frame().wire_len(), || error)
        .map_err(|_| ReplyRefused::QueueFull)?;
    let _ = adapter.resolve_egress(token, EgressResolution::Queued);
    Ok(())
}

pub(crate) fn write_idle_egress(
    adapter: &mut impl HarnessAdapter,
    egress: Vec<AdapterEgress>,
    transport: &mut impl EgressTransport,
) -> Result<(), AdapterPumpError> {
    let stopped = AdapterPumpError::TeardownRequired;
    if egress.iter().any(|value| !value.token().idle_writable()) {
        return Err(AdapterPumpError::Frame(
            sage_acp_core::FrameFailure::kind_only(sage_acp_core::FrameFailureKind::IdleEgress),
        ));
    }
    for value in egress {
        let token = value.token();
        if token.is_mandatory() && adapter.commit_mandatory_egress(token).is_err() {
            return Err(stopped(TeardownReason::MandatoryCommitFailed));
        }
        adapter
            .resolve_egress(token.clone(), EgressResolution::Queued)
            .map_err(|_| stopped(TeardownReason::EgressResolutionFailed))?;
        let is_reply = token.is_reply();
        let resolution = EgressResolution::from(transport.write(value.frame()));
        adapter
            .resolve_egress(value.into_token(), resolution)
            .map_err(|_| {
                stopped(if is_reply {
                    TeardownReason::ReplyUndeliverable
                } else {
                    TeardownReason::IdleEgressFailed
                })
            })?;
        if resolution != EgressResolution::Written
            && !(is_reply && resolution == EgressResolution::WriteZeroBytes)
        {
            return Err(stopped(TeardownReason::IdleEgressFailed));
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
        let items = super::steer::steered_prompt_items(&prompt, &client_message_id)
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
        self.pending_steer_items = Some(items);
        self.steer_response = None;
        Ok((disposition, request_id))
    }

    pub fn take_steer_response(&mut self, request_id: u64) -> Option<bool> {
        if self.pending_steer_request != Some(request_id) {
            return None;
        }
        let response = self.steer_response.take()?;
        self.pending_steer_request = None;
        self.pending_steer_items = None;
        Some(response)
    }

    pub(crate) fn expire_steer(&mut self, request_id: u64) {
        if self.pending_steer_request == Some(request_id) {
            self.pending_steer_request = None;
            self.pending_steer_items = None;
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
        let is_reply = egress.token().is_reply();
        let resolution = EgressResolution::from(transport.write(egress.frame()));
        let resolved = self.adapter.resolve_egress(egress.into_token(), resolution);
        if resolution == EgressResolution::DeliveryUnknown {
            self.teardown = true;
            if is_reply || resolved.is_ok() {
                return Ok(FlushDisposition::DeliveryUnknown);
            }
        }
        if resolved.is_err() {
            return Err(self.tear_down(if is_reply {
                TeardownReason::ReplyUndeliverable
            } else {
                TeardownReason::EgressResolutionFailed
            }));
        }
        if resolution != EgressResolution::Written {
            return if mandatory {
                Err(self.tear_down(TeardownReason::MandatoryEgressFailed))
            } else {
                Ok(FlushDisposition::ZeroBytes)
            };
        }
        if let Some(request) = written_permission
            && let Some(pending) = self
                .pending_permissions
                .iter_mut()
                .find(|pending| pending.intent.external_request_id.as_str() == request)
        {
            pending.written = pending.settles_as.is_some();
        }
        Ok(FlushDisposition::Written)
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
        if value.token().is_reply() {
            return match queue_reply(&mut self.adapter, &mut self.egress, value) {
                Ok(()) => Ok(QueueDisposition::Queued),
                Err(ReplyRefused::QueueFull) => Err(AdapterPumpError::Backpressure),
                Err(ReplyRefused::Unresolved) => {
                    Err(self.tear_down(TeardownReason::ReplyUndeliverable))
                }
            };
        }
        let token = value.token().clone();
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
        let Err(queue_error) = result else {
            return match self.adapter.resolve_egress(token, EgressResolution::Queued) {
                Ok(()) => Ok(QueueDisposition::Queued),
                Err(_) => Err(self.tear_down(TeardownReason::EgressResolutionFailed)),
            };
        };
        tracing::warn!(
            ?queue_error,
            is_control = control,
            bytes,
            "adapter pump egress queue rejected frame"
        );
        let mandatory = token.is_mandatory();
        let resolved = self
            .adapter
            .resolve_egress(token, EgressResolution::QueueRejected);
        Err(if mandatory {
            self.tear_down(TeardownReason::MandatoryEgressFailed)
        } else if resolved.is_err() {
            self.tear_down(TeardownReason::EgressResolutionFailed)
        } else {
            AdapterPumpError::Backpressure
        })
    }
}
