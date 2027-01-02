use crate::{ProjectionPublishStatus, TurnNotice};
use sage_acp_core::{AdapterEgress, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{
    contract::{ProjectionRevision, SageServerRequestId},
    intent::NormalizedPayload,
    lifecycle::TurnState,
    permissions::PermissionIntent,
};
use sage_core::limits::LIMITS;

use super::{
    AdapterPump, PendingPermission,
    batch_journal::AdapterBatchJournal,
    error::{AdapterPumpError, TeardownReason},
    events::DurableAdapterEvent,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) async fn commit_and_egress(
        &mut self,
        durable: Vec<DurableAdapterEvent>,
        actual_bytes: usize,
        egress: Vec<AdapterEgress>,
    ) -> Result<(), AdapterPumpError> {
        let permission_limit = LIMITS.queues.server_requests_per_session as usize;
        let mut new_permissions = Vec::new();
        let mut resolved = Vec::new();
        let mut terminal = None;
        for event in &durable {
            match event {
                DurableAdapterEvent::PermissionRequest { intent, now_millis } => {
                    if self.pending_permissions.len() + new_permissions.len() >= permission_limit {
                        return Err(self.tear_down(TeardownReason::PendingPermissionLimit));
                    }
                    new_permissions.push(PendingPermission {
                        intent: intent.clone(),
                        written: false,
                        settles_as: None,
                        auto_resolve_at_millis: auto_resolve_at(intent, *now_millis),
                    });
                }
                DurableAdapterEvent::PermissionResolved { request_id, .. } => {
                    resolved.push(request_id.clone());
                }
                DurableAdapterEvent::Turn { state, .. } if state.is_terminal() => {
                    terminal = Some(*state);
                }
                _ => {}
            }
        }
        let left_open = self
            .pending_permissions
            .iter()
            .any(|pending| !withdrawn(pending, &resolved));
        if terminal.is_some() && (left_open || !new_permissions.is_empty()) {
            return Err(self.tear_down(TeardownReason::OpenPermissionAtTurnEnd));
        }
        let committed = if durable.is_empty() {
            None
        } else {
            let receipt = self
                .journal
                .commit(durable, actual_bytes)
                .await
                .map_err(|error| self.fail_journal(error))?;
            if self.accept_receipt(&receipt, terminal).is_err() {
                return Err(self.tear_down(TeardownReason::ReceiptMismatch));
            }
            Some(receipt)
        };

        for pending in &self.pending_permissions {
            if withdrawn(pending, &resolved) {
                if self.withdrawn_permissions.len() >= permission_limit {
                    self.withdrawn_permissions.pop_front();
                }
                self.withdrawn_permissions
                    .push_back(pending.intent.request_id.clone());
            }
        }
        self.pending_permissions
            .retain(|pending| !withdrawn(pending, &resolved));
        let permission_wait_path = !new_permissions.is_empty();
        let turn_notice = TurnNotice::possible_if(
            permission_wait_path || terminal.is_some_and(TurnState::is_notified_outcome),
        );
        self.pending_permissions.append(&mut new_permissions);
        let mut queued = Ok(());
        for value in egress {
            if permission_wait_path && value.token().is_mandatory() {
                continue;
            }
            queued = self
                .commit_mandatory(&value)
                .and_then(|()| self.enqueue(value).map(drop));
            if queued.is_err() {
                break;
            }
        }
        if let Some(mut receipt) = committed {
            let (stream_deltas, text_delta_only) = receipt.take_stream_deltas();
            for delta in stream_deltas {
                self.publisher.publish_stream_delta(delta);
            }
            self.publish_projection(
                receipt.projection_revision,
                receipt.child_projection_epoch.unwrap_or(0),
                turn_notice,
                text_delta_only,
            )?;
        }
        queued
    }

    pub(super) fn publish_revision(
        &mut self,
        projection_revision: ProjectionRevision,
    ) -> Result<(), AdapterPumpError> {
        self.publish_projection(projection_revision, 0, TurnNotice::None, false)
    }

    fn publish_projection(
        &mut self,
        projection_revision: ProjectionRevision,
        child_projection_epoch: u64,
        turn_notice: TurnNotice,
        text_delta_only: bool,
    ) -> Result<(), AdapterPumpError> {
        let disposition = self
            .publisher
            .publish_committed_with_delta_hint(
                sage_acp_core::ProjectionChangedV1 {
                    child_projection_epoch,
                    ..sage_acp_core::ProjectionChangedV1::for_owner(
                        &self.intent.owner,
                        projection_revision,
                    )
                },
                turn_notice,
                text_delta_only,
            )
            .map_err(|_| {
                self.projection_recovery_required = true;
                AdapterPumpError::RecoveryRequired
            })?;
        match disposition {
            ProjectionPublishStatus::BootstrapRequired => {
                self.projection_recovery_required = true;
                Err(AdapterPumpError::BootstrapRequired)
            }
            ProjectionPublishStatus::RecoveryRequired => {
                self.projection_recovery_required = true;
                Err(AdapterPumpError::RecoveryRequired)
            }
            ProjectionPublishStatus::Published | ProjectionPublishStatus::Coalesced => Ok(()),
        }
    }
}

fn auto_resolve_at(intent: &PermissionIntent, received_millis: i64) -> Option<i64> {
    let payload =
        serde_json::from_str::<NormalizedPayload>(&intent.normalized_payload_json).ok()?;
    let NormalizedPayload::PermissionRequest {
        user_input: Some(request),
        ..
    } = payload
    else {
        return None;
    };
    let window = i64::try_from(request.auto_resolution_window_ms()?).ok()?;
    Some(received_millis.saturating_add(window))
}

fn withdrawn(pending: &PendingPermission, resolved: &[SageServerRequestId]) -> bool {
    pending.settles_as.is_none() && resolved.contains(&pending.intent.request_id)
}
