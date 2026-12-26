use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_acp_store::{
    AdapterActivityItemCommand, AdapterInboundEvent, ChildLiveItemCommand, FilePairCommand,
    ItemIngressCommand, RequestStateCommand, SessionEventCommand, TurnSpendCommand,
    TurnTerminalReasonCommand, TurnUsageSnapshotCommand, hex_digest,
};
use sage_core::limits::{DIFF_SIDE_BYTES_MAX, LIMITS};

use super::{Batch, ensure, item, item_bytes, reject, verify_payload};
use crate::adapter_pump::{
    DurableActivityItem, DurableAdapterEvent, JournalRejectReason as Reject, PumpJournalError,
};

const TERMINAL_MESSAGE_BYTES: usize = 8192;
const FIXED_FIELDS_BYTES: usize = 128;

fn length(text: Option<&String>) -> usize {
    text.map_or(0, String::len)
}

impl Batch<'_> {
    pub(super) fn convert(
        &self,
        event: DurableAdapterEvent,
    ) -> Result<(AdapterInboundEvent, usize), PumpJournalError> {
        Ok(match event {
            DurableAdapterEvent::Turn {
                scope,
                state,
                native_turn_id,
                now_millis,
            } => {
                self.scope_bytes(&scope)?;
                let bytes = native_turn_id.as_ref().map_or(0, |id| id.as_str().len());
                let turn = AdapterInboundEvent::Turn {
                    native_turn_id,
                    state,
                    now_millis,
                };
                (turn, bytes)
            }
            DurableAdapterEvent::Item {
                scope,
                external_item_id,
                lifecycle,
                tool_state,
                payload,
                payload_digest,
                encoded_payload,
                now_millis,
            } => {
                let scope_bytes = self.scope_bytes(&scope)?;
                let item = ItemIngressCommand {
                    tool_state,
                    encoded_payload,
                    ..item(
                        scope,
                        external_item_id,
                        lifecycle,
                        payload,
                        payload_digest,
                        now_millis,
                    )
                };
                let bytes = scope_bytes + item_bytes(&item)?;
                (AdapterInboundEvent::Item(item), bytes)
            }
            DurableAdapterEvent::RuntimePayload {
                scope,
                external_item_id,
                payload,
                payload_digest,
                now_millis,
            } => {
                let lifecycle = match payload {
                    NormalizedPayload::Error { .. } => ItemLifecycle::Failed,
                    NormalizedPayload::Unsupported { .. } => ItemLifecycle::Unsupported,
                    _ => return Err(reject(Reject::ScopeOrShape)),
                };
                let scope_bytes = self.scope_bytes(&scope)?;
                let item = item(
                    scope,
                    external_item_id,
                    lifecycle,
                    payload,
                    payload_digest,
                    now_millis,
                );
                let bytes = scope_bytes + item_bytes(&item)?;
                (AdapterInboundEvent::Item(item), bytes)
            }
            DurableAdapterEvent::ChildThreadItem {
                scope,
                external_item_id,
                lifecycle,
                payload,
                payload_digest,
                child_thread_id,
                now_millis,
            } => {
                ensure(
                    matches!(payload, NormalizedPayload::Collaboration { .. }),
                    Reject::ScopeOrShape,
                )?;
                let scope_bytes = self.scope_bytes(&scope)?;
                let item = item(
                    scope,
                    external_item_id,
                    lifecycle,
                    payload,
                    payload_digest,
                    now_millis,
                );
                let bytes =
                    scope_bytes + item_bytes(&item)? + self.child_bytes(&child_thread_id)?;
                let child = AdapterInboundEvent::ChildThreadItem {
                    item,
                    child_thread_id,
                };
                (child, bytes)
            }
            DurableAdapterEvent::ChildLiveItem {
                scope,
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
                payload_digest,
                now_millis,
            } => {
                let fits = match payload {
                    NormalizedPayload::Text { .. } => role.is_some(),
                    NormalizedPayload::ToolCall { .. }
                    | NormalizedPayload::FileChangeDiff { .. }
                    | NormalizedPayload::ThoughtSummary { .. } => role.is_none(),
                    _ => false,
                };
                ensure(fits, Reject::ScopeOrShape)?;
                let bytes = self.scope_bytes(&scope)?
                    + self.child_bytes(&child_thread_id)?
                    + child_turn_id.as_str().len()
                    + item_id.as_str().len()
                    + payload_digest.len()
                    + verify_payload(&payload, &payload_digest)?;
                let child = AdapterInboundEvent::ChildLiveItem(ChildLiveItemCommand {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                    now_millis,
                });
                (child, bytes)
            }
            DurableAdapterEvent::ChildTurnStatus {
                scope,
                child_thread_id,
                child_turn_id,
                status,
                now_millis,
            } => {
                ensure(
                    status == TurnState::Running
                        || (status.is_terminal() && status != TurnState::DeliveryUnknown),
                    Reject::ScopeOrShape,
                )?;
                let bytes = self.scope_bytes(&scope)?
                    + self.child_bytes(&child_thread_id)?
                    + child_turn_id.as_str().len()
                    + FIXED_FIELDS_BYTES;
                let child = AdapterInboundEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                    now_millis,
                };
                (child, bytes)
            }
            DurableAdapterEvent::ActivityItem(activity) => self.activity(*activity)?,
            DurableAdapterEvent::Session {
                scope,
                event,
                now_millis,
            } => {
                ensure(
                    scope.owner == self.intent.owner && scope.binding_digest == self.binding_digest,
                    Reject::ScopeOrShape,
                )?;
                let event_bytes =
                    serde_json::to_vec(&event).map_err(|_| reject(Reject::ScopeOrShape))?;
                let bytes = scope.owner.id_bytes() + scope.binding_digest.len() + event_bytes.len();
                let session = SessionEventCommand { event, now_millis };
                (AdapterInboundEvent::Session(session), bytes)
            }
            DurableAdapterEvent::UsageSnapshot {
                scope,
                input_tokens,
                output_tokens,
                context_window,
                now_millis,
            } => {
                let usage = TurnUsageSnapshotCommand {
                    input_tokens,
                    output_tokens,
                    context_window,
                    now_millis,
                };
                let bytes = self.scope_bytes(&scope)? + FIXED_FIELDS_BYTES;
                (AdapterInboundEvent::UsageSnapshot(usage), bytes)
            }
            DurableAdapterEvent::TurnSpend {
                scope,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micros,
                model_id,
                provider_id,
                now_millis,
            } => {
                let bytes = self.scope_bytes(&scope)?
                    + length(model_id.as_ref())
                    + length(provider_id.as_ref())
                    + FIXED_FIELDS_BYTES;
                let spend = TurnSpendCommand {
                    input_tokens,
                    output_tokens,
                    cache_read_tokens,
                    cache_write_tokens,
                    cost_micros,
                    model_id,
                    provider_id,
                    now_millis,
                };
                (AdapterInboundEvent::TurnSpend(spend), bytes)
            }
            DurableAdapterEvent::TerminalReason {
                scope,
                reason,
                message,
                remediation,
                resets_at_ms,
                now_millis,
            } => {
                let (said, advised) = (length(message.as_ref()), length(remediation.as_ref()));
                ensure(
                    said.max(advised) <= TERMINAL_MESSAGE_BYTES,
                    Reject::PayloadTooLarge,
                )?;
                let bytes = self.scope_bytes(&scope)? + said + advised;
                let reason = TurnTerminalReasonCommand {
                    reason,
                    message,
                    remediation,
                    resets_at_ms,
                    now_millis,
                };
                (AdapterInboundEvent::TerminalReason(reason), bytes)
            }
            DurableAdapterEvent::FilePair {
                scope,
                external_item_id,
                old_text,
                new_text,
                now_millis,
            } => {
                ensure(
                    old_text.len().max(new_text.len()) <= DIFF_SIDE_BYTES_MAX,
                    Reject::PayloadTooLarge,
                )?;
                let bytes = self.scope_bytes(&scope)?
                    + external_item_id.as_str().len()
                    + old_text.len()
                    + new_text.len();
                let pair = FilePairCommand {
                    owner: scope.owner,
                    turn_id: scope.turn_id,
                    external_item_id,
                    old_text,
                    new_text,
                    now_millis,
                };
                (AdapterInboundEvent::FilePair(pair), bytes)
            }
            DurableAdapterEvent::AgentWrite {
                scope,
                resource,
                digest,
                now_millis,
            } => {
                let bytes = self.scope_bytes(&scope)?
                    + resource.root_id.as_str().len()
                    + resource.relative_path.as_str().len()
                    + FIXED_FIELDS_BYTES;
                let write = AdapterInboundEvent::AgentWrite {
                    resource,
                    digest,
                    now_millis,
                };
                (write, bytes)
            }
            DurableAdapterEvent::PermissionRequest { intent, now_millis } => {
                let json = &intent.normalized_payload_json;
                ensure(
                    json.len() <= LIMITS.wire.permission_payload_bytes as usize
                        && hex_digest(json.as_bytes()) == intent.normalized_payload_digest,
                    Reject::ScopeOrShape,
                )?;
                let bytes =
                    self.owned_bytes(&intent.owner, &intent.turn_id, &intent.binding_digest)?
                        + intent.request_id.as_str().len()
                        + intent.external_request_id.as_str().len()
                        + json.len()
                        + intent.payload_digest.len()
                        + intent.normalized_payload_digest.len();
                let request = AdapterInboundEvent::PermissionRequest { intent, now_millis };
                (request, bytes)
            }
            DurableAdapterEvent::PermissionResolved {
                scope,
                request_id,
                state,
                now_millis,
            } => {
                ensure(state.is_terminal(), Reject::ScopeOrShape)?;
                let bytes = self.scope_bytes(&scope)? + request_id.as_str().len();
                let resolved = RequestStateCommand {
                    owner: scope.owner,
                    turn_id: scope.turn_id,
                    request_id,
                    state,
                    kept_answers: None,
                    user_deny_note: None,
                    now_millis,
                };
                (AdapterInboundEvent::PermissionResolved(resolved), bytes)
            }
        })
    }

    fn activity(
        &self,
        activity: DurableActivityItem,
    ) -> Result<(AdapterInboundEvent, usize), PumpJournalError> {
        activity
            .provenance
            .validate_for_persistence()
            .map_err(|_| reject(Reject::ScopeOrShape))?;
        let provenance = serde_json::to_string(&activity.provenance)
            .map_err(|_| reject(Reject::ScopeOrShape))?;
        ensure(
            provenance.len() <= LIMITS.wire.metadata_bytes as usize,
            Reject::PayloadTooLarge,
        )?;
        let parent = activity.parent_external_activity_id.as_ref();
        let names = self.scope_bytes(&activity.scope)?
            + std::mem::size_of::<AdapterActivityItemCommand>()
            + activity.external_activity_id.as_str().len()
            + parent.map_or(0, |id| id.as_str().len())
            + activity.parent_external_item_id.as_str().len()
            + activity.activity_kind.as_str().len()
            + provenance.len();
        let item = ItemIngressCommand {
            tool_state: activity.item_tool_state,
            ..item(
                activity.scope,
                activity.external_item_id,
                activity.item_lifecycle,
                activity.payload,
                activity.payload_digest,
                activity.now_millis,
            )
        };
        let bytes = names + item_bytes(&item)?;
        let command = AdapterActivityItemCommand {
            external_activity_id: activity.external_activity_id,
            activity_kind: activity.activity_kind,
            parent_external_activity_id: activity.parent_external_activity_id,
            parent_external_item_id: activity.parent_external_item_id,
            role: activity.role,
            activity_lifecycle: activity.activity_lifecycle,
            depth: activity.depth,
            observed_sequence: activity.observed_sequence,
            provenance: activity.provenance,
            provenance_digest: hex_digest(provenance.as_bytes()),
            item,
        };
        Ok((AdapterInboundEvent::ActivityItem(Box::new(command)), bytes))
    }
}
