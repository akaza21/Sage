use sage_acp_core::{AdapterEvent, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{
    intent::{ExternalId, NormalizedPayload},
    lifecycle::TurnState,
};
use sage_core::limits::LIMITS;

use super::{
    AdapterPump,
    batch_journal::AdapterBatchJournal,
    coalescer::NormalizedFact,
    error::AdapterPumpError,
    events::{DurableActivityItem, DurableAdapterEvent},
    payload::payload_estimate_bytes,
    payload_degrade::{fit_observation_meta, fit_observation_payload},
};

mod agent_write;
mod critical;
mod permission;
mod session;
mod terminal_reason;
mod validate;
pub(super) use critical::control_critical;
use permission::PermissionRequestEvent;
pub(super) use session::session_fact;
pub(super) use validate::{
    downgrade_preceding_file_change, file_pair_exceeds_diff_caps, validate_batch,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    fn synthetic_item_id(&mut self) -> Result<ExternalId, AdapterPumpError> {
        self.next_synthetic_item = self
            .next_synthetic_item
            .checked_add(1)
            .filter(|value| *value <= i64::MAX as u64)
            .ok_or(AdapterPumpError::BatchCapacity)?;
        ExternalId::new(
            "runtimeItemId",
            format!(
                "sage-runtime-{}-{}",
                self.intent.runtime_epoch.get(),
                self.next_synthetic_item
            ),
        )
        .map_err(|_| AdapterPumpError::BatchCapacity)
    }

    pub(super) fn normalize(
        &mut self,
        event: AdapterEvent,
        now_millis: i64,
        terminal: Option<TurnState>,
    ) -> Result<Option<NormalizedFact>, AdapterPumpError> {
        match event {
            AdapterEvent::TerminalReason {
                id,
                reason,
                message,
                remediation,
                resets_at_ms,
            } if self.exact_turn(&id) && terminal.is_none() => {
                Ok(Some(terminal_reason::normalize(
                    self.scope(),
                    reason,
                    message,
                    remediation,
                    resets_at_ms,
                    now_millis,
                )))
            }
            AdapterEvent::SteerResponse {
                request_id,
                accepted: true,
            } => self.steered_item(request_id, now_millis, terminal),
            AdapterEvent::Turn { id, state } if self.exact_turn(&id) => {
                if terminal.is_some() {
                    return Ok(None);
                }
                Ok(Some(NormalizedFact::new(
                    DurableAdapterEvent::Turn {
                        native_turn_id: id.turn_id,
                        scope: self.scope(),
                        state,
                        now_millis,
                    },
                    0,
                )))
            }
            AdapterEvent::Item {
                id,
                lifecycle,
                tool_state,
                payload,
            } if self.exact_turn(&id) && terminal.is_none() => {
                let (payload, encoded_payload, payload_bytes) = fit_observation_payload(payload)?;
                let exact_payload_bytes = encoded_payload.as_ref().map(|e| e.len());
                let payload_digest = encoded_payload
                    .as_ref()
                    .map_or_else(String::new, |e| e.digest().to_owned());
                Ok(Some(NormalizedFact {
                    event: DurableAdapterEvent::Item {
                        scope: self.scope(),
                        external_item_id: id.external_id,
                        lifecycle,
                        tool_state,
                        payload,
                        payload_digest,
                        encoded_payload,
                        now_millis,
                    },
                    payload_bytes,
                    exact_payload_bytes,
                }))
            }
            AdapterEvent::ChildThreadItem {
                id,
                lifecycle,
                payload,
                child_thread_id,
            } if self.exact_turn(&id) && terminal.is_none() => {
                if !matches!(payload, NormalizedPayload::Collaboration { .. })
                    || child_thread_id == self.intent.external_session_id
                {
                    return Err(AdapterPumpError::Intent);
                }
                let (payload, payload_digest, payload_bytes, exact_payload_bytes) =
                    fit_observation_meta(payload)?;
                Ok(Some(NormalizedFact {
                    event: DurableAdapterEvent::ChildThreadItem {
                        scope: self.scope(),
                        external_item_id: id.external_id,
                        lifecycle,
                        payload,
                        payload_digest,
                        child_thread_id,
                        now_millis,
                    },
                    payload_bytes,
                    exact_payload_bytes,
                }))
            }
            AdapterEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
            } => {
                let (payload, payload_digest, payload_bytes, exact_payload_bytes) =
                    fit_observation_meta(payload)?;
                Ok(Some(NormalizedFact {
                    event: DurableAdapterEvent::ChildLiveItem {
                        scope: self.scope(),
                        child_thread_id,
                        child_turn_id,
                        item_id,
                        role,
                        lifecycle,
                        tool_state,
                        payload,
                        payload_digest,
                        now_millis,
                    },
                    payload_bytes,
                    exact_payload_bytes,
                }))
            }
            AdapterEvent::ChildTurnStatus {
                child_thread_id,
                child_turn_id,
                status,
            } => Ok(Some(NormalizedFact::new(
                DurableAdapterEvent::ChildTurnStatus {
                    scope: self.scope(),
                    child_thread_id,
                    child_turn_id,
                    status,
                    now_millis,
                },
                64,
            ))),
            AdapterEvent::FilePair {
                id,
                external_item_id,
                old_text,
                new_text,
            } if self.exact_turn(&id) && terminal.is_none() => {
                let bytes = old_text
                    .len()
                    .checked_add(new_text.len())
                    .ok_or(AdapterPumpError::BatchCapacity)?;
                if bytes > LIMITS.queues.journal_bytes_per_transaction as usize {
                    return Err(AdapterPumpError::BatchCapacity);
                }
                Ok(Some(NormalizedFact::new(
                    DurableAdapterEvent::FilePair {
                        scope: self.scope(),
                        external_item_id,
                        old_text,
                        new_text,
                        now_millis,
                    },
                    bytes,
                )))
            }
            AdapterEvent::ActivityItem(activity)
                if self.exact_turn(&activity.activity_id)
                    && self.exact_turn(&activity.item_id)
                    && self.exact_turn(&activity.parent_item_id)
                    && activity
                        .parent_activity_id
                        .as_ref()
                        .is_none_or(|parent| self.exact_turn(parent))
                    && terminal.is_none() =>
            {
                let sage_acp_core::AdapterActivityItem {
                    activity_id,
                    item_id,
                    parent_activity_id,
                    parent_item_id,
                    activity_kind,
                    role,
                    activity_lifecycle,
                    depth,
                    observed_sequence,
                    provenance,
                    item_lifecycle,
                    item_tool_state,
                    payload,
                } = *activity;
                let (payload, payload_digest, payload_bytes, exact_payload_bytes) =
                    fit_observation_meta(payload)?;
                Ok(Some(NormalizedFact {
                    event: DurableAdapterEvent::ActivityItem(Box::new(DurableActivityItem {
                        scope: self.scope(),
                        external_activity_id: activity_id.external_id,
                        external_item_id: item_id.external_id,
                        parent_external_activity_id: parent_activity_id
                            .map(|parent| parent.external_id),
                        parent_external_item_id: parent_item_id.external_id,
                        activity_kind,
                        role,
                        activity_lifecycle,
                        depth,
                        observed_sequence,
                        provenance,
                        item_lifecycle,
                        item_tool_state,
                        payload,
                        payload_digest,
                        now_millis,
                    })),
                    payload_bytes,
                    exact_payload_bytes,
                }))
            }
            AdapterEvent::Usage { turn_id, payload } if self.exact_turn(&turn_id) => {
                let NormalizedPayload::Usage {
                    input_tokens,
                    output_tokens,
                    context_window,
                } = payload
                else {
                    return Err(AdapterPumpError::Intent);
                };
                let payload_bytes = payload_estimate_bytes(&NormalizedPayload::Usage {
                    input_tokens,
                    output_tokens,
                    context_window,
                })?;
                Ok(Some(NormalizedFact::new(
                    DurableAdapterEvent::UsageSnapshot {
                        scope: self.scope(),
                        input_tokens,
                        output_tokens,
                        context_window,
                        now_millis,
                    },
                    payload_bytes,
                )))
            }
            AdapterEvent::TurnSpend {
                turn_id,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micros,
                model_id,
                provider_id,
            } if self.exact_turn(&turn_id) => {
                let extra = model_id.as_ref().map_or(0, String::len)
                    + provider_id.as_ref().map_or(0, String::len);
                Ok(Some(NormalizedFact::new(
                    DurableAdapterEvent::TurnSpend {
                        scope: self.scope(),
                        input_tokens,
                        output_tokens,
                        cache_read_tokens,
                        cache_write_tokens,
                        cost_micros,
                        model_id,
                        provider_id,
                        now_millis,
                    },
                    64 + extra,
                )))
            }
            AdapterEvent::PermissionRequest {
                turn_id,
                item_id,
                external_request_id,
                payload,
                request_payload_digest,
            } => self.permission_request(
                PermissionRequestEvent {
                    turn_id,
                    item_id,
                    external_request_id,
                    payload,
                    request_payload_digest,
                },
                terminal,
                now_millis,
            ),
            AdapterEvent::PermissionResolved {
                turn_id,
                external_request_id,
                state,
            } if self.exact_turn(&turn_id) && state.is_terminal() => {
                self.permission_resolved(external_request_id, state, now_millis)
            }
            AdapterEvent::Session { id, event } if self.exact_session(&id) => {
                Ok(Some(session_fact(self.session_scope(), event, now_millis)?))
            }
            AdapterEvent::Error(payload) | AdapterEvent::Unsupported(payload)
                if terminal.is_none() =>
            {
                self.runtime_payload(payload, now_millis, None)
            }
            AdapterEvent::SessionReady { id, .. } if !self.exact_session(&id) => Ok(None),
            AdapterEvent::Turn { .. }
            | AdapterEvent::TerminalReason { .. }
            | AdapterEvent::Item { .. }
            | AdapterEvent::ChildThreadItem { .. }
            | AdapterEvent::FilePair { .. }
            | AdapterEvent::ActivityItem(_)
            | AdapterEvent::Usage { .. }
            | AdapterEvent::TurnSpend { .. }
            | AdapterEvent::Session { .. }
            | AdapterEvent::PermissionResolved { .. }
            | AdapterEvent::Error(_)
            | AdapterEvent::Unsupported(_) => Ok(None),
            AdapterEvent::IgnoredLate | AdapterEvent::IgnoredDuplicate | AdapterEvent::Absorbed => {
                Ok(None)
            }
            AdapterEvent::Initialized { .. }
            | AdapterEvent::SessionReady { .. }
            | AdapterEvent::Models { .. }
            | AdapterEvent::Acknowledged
            | AdapterEvent::TurnStarted { .. }
            | AdapterEvent::SteerResponse { .. } => Ok(None),
        }
    }

    fn runtime_payload(
        &mut self,
        payload: NormalizedPayload,
        now_millis: i64,
        external_item_id: Option<ExternalId>,
    ) -> Result<Option<NormalizedFact>, AdapterPumpError> {
        let (payload, payload_digest, payload_bytes, exact_payload_bytes) =
            fit_observation_meta(payload)?;
        Ok(Some(NormalizedFact {
            event: DurableAdapterEvent::RuntimePayload {
                scope: self.scope(),
                external_item_id: match external_item_id {
                    Some(value) => value,
                    None => self.synthetic_item_id()?,
                },
                payload,
                payload_digest,
                now_millis,
            },
            payload_bytes,
            exact_payload_bytes,
        }))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn latch_frame<T>(
        &mut self,
        failure: sage_acp_core::FrameFailure,
    ) -> Result<T, AdapterPumpError> {
        self.pending.clear();
        self.teardown = true;
        Err(AdapterPumpError::Frame(failure))
    }
}
