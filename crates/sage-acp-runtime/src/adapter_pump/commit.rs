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
    batch_journal::{AdapterBatchJournal, JournalReceipt, PumpJournalError},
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
        new_permissions
            .try_reserve_exact(permission_limit)
            .map_err(|_| AdapterPumpError::BatchCapacity)?;
        for event in &durable {
            if let DurableAdapterEvent::PermissionRequest { intent, now_millis } = event {
                if self
                    .pending_permissions
                    .len()
                    .checked_add(new_permissions.len())
                    .is_none_or(|count| count >= permission_limit)
                {
                    self.teardown = true;
                    return Err(AdapterPumpError::TeardownRequired(
                        TeardownReason::PendingPermissionLimit,
                    ));
                }
                new_permissions.push((intent.clone(), auto_resolve_at(intent, *now_millis)));
            }
        }
        let resolved: Vec<SageServerRequestId> = durable
            .iter()
            .filter_map(|event| match event {
                DurableAdapterEvent::PermissionResolved { request_id, .. } => {
                    Some(request_id.clone())
                }
                _ => None,
            })
            .collect();
        let terminal = durable.iter().rev().find_map(|event| match event {
            DurableAdapterEvent::Turn { state, .. } if state.is_terminal() => Some(*state),
            _ => None,
        });
        if terminal.is_some()
            && (self
                .pending_permissions
                .iter()
                .any(|pending| !withdrawn(pending, &resolved))
                || !new_permissions.is_empty())
        {
            self.pending.clear();
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::OpenPermissionAtTurnEnd,
            ));
        }
        let committed = if durable.is_empty() {
            None
        } else {
            match self.journal.commit(durable, actual_bytes).await {
                Ok(receipt) => Some(receipt),
                Err(error @ PumpJournalError::CommitUnknown) => {
                    self.pending.clear();
                    self.teardown = true;
                    return Err(AdapterPumpError::Journal(error));
                }
                Err(PumpJournalError::Rejected(reason)) => {
                    self.pending.clear();
                    self.teardown = true;
                    return Err(AdapterPumpError::TeardownRequired(
                        TeardownReason::JournalRejected(reason),
                    ));
                }
            }
        };
        if let Some(receipt) = committed.as_ref()
            && self.accept_receipt(receipt, terminal).is_err()
        {
            self.pending.clear();
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::ReceiptMismatch,
            ));
        }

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
        for (intent, auto_resolve_at_millis) in new_permissions {
            self.pending_permissions.push(PendingPermission {
                intent,
                written: false,
                settles_as: None,
                auto_resolve_at_millis,
            });
        }
        let mut egress_error = None;
        for value in egress {
            if permission_wait_path && value.token().is_mandatory() {
                continue;
            }
            if value.token().is_mandatory()
                && self.adapter.commit_mandatory_egress(value.token()).is_err()
            {
                self.teardown = true;
                egress_error = Some(AdapterPumpError::TeardownRequired(
                    TeardownReason::MandatoryCommitFailed,
                ));
                break;
            }
            if let Err(error) = self.enqueue(value) {
                egress_error = Some(error);
                break;
            }
        }
        if let Some(receipt) = committed {
            self.publish(receipt, turn_notice)?;
        }
        if let Some(error) = egress_error {
            return Err(error);
        }
        Ok(())
    }

    fn publish(
        &mut self,
        receipt: JournalReceipt,
        turn_notice: TurnNotice,
    ) -> Result<(), AdapterPumpError> {
        self.publish_projection(
            receipt.projection_revision,
            receipt.child_projection_epoch.unwrap_or(0),
            turn_notice,
        )
    }

    pub(super) fn publish_revision(
        &mut self,
        projection_revision: ProjectionRevision,
    ) -> Result<(), AdapterPumpError> {
        self.publish_projection(projection_revision, 0, TurnNotice::None)
    }

    fn publish_projection(
        &mut self,
        projection_revision: ProjectionRevision,
        child_projection_epoch: u64,
        turn_notice: TurnNotice,
    ) -> Result<(), AdapterPumpError> {
        let disposition = self
            .publisher
            .publish_committed_with(
                sage_acp_core::ProjectionChangedV1 {
                    project_id: self.intent.project_id.clone(),
                    chat_id: self.intent.chat_id.clone(),
                    session_id: self.intent.session_id.clone(),
                    projection_revision,
                    child_projection_epoch,
                },
                turn_notice,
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
