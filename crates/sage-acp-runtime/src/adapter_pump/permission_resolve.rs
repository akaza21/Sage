use sage_acp_core::{AdapterCommand, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{contract::SageServerRequestId, lifecycle::ServerRequestState};

use super::{
    AdapterPump,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::{AdapterPumpError, TeardownReason},
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub async fn resolve_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: sage_acp_protocol::permissions::PermissionDecision,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        self.ensure_live()?;
        let Some(pending) = self
            .pending_permissions
            .iter()
            .find(|pending| &pending.intent.request_id == request_id)
        else {
            let withdrawn = self
                .withdrawn_permissions
                .iter()
                .position(|id| id == request_id);
            return match withdrawn {
                Some(index) => {
                    self.withdrawn_permissions.remove(index);
                    Err(AdapterPumpError::PermissionWithdrawn)
                }
                None => Err(AdapterPumpError::Intent),
            };
        };
        if pending.settles_as.is_some() {
            return Err(AdapterPumpError::Intent);
        }
        if decision == sage_acp_protocol::permissions::PermissionDecision::Ask {
            let None = sage_acp_core::resolve_later_permission(
                request_id,
                &sage_acp_protocol::permissions::PermissionDecision::Ask,
                None,
            )
            .map_err(|_| AdapterPumpError::Intent)?
            else {
                return Err(AdapterPumpError::Intent);
            };
            return Ok(());
        }
        let allowed = decision.resolves_allowed();
        let intent = pending.intent.clone();
        let egress = self.adapter.command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(intent.external_request_id.as_str())
                .map_err(|_| AdapterPumpError::Intent)?,
            decision,
        })?;
        if egress.token().is_mandatory()
            && self
                .adapter
                .commit_mandatory_egress(egress.token())
                .is_err()
        {
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::MandatoryCommitFailed,
            ));
        }
        let (committed, settles_as) = if allowed {
            (
                ServerRequestState::AllowCommitted,
                ServerRequestState::ResolvedAllowed,
            )
        } else {
            (
                ServerRequestState::DeclineCommitted,
                ServerRequestState::ResolvedDeclined,
            )
        };
        let revision = match self
            .journal
            .transition_permission(&intent, committed, now_millis)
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
        self.publish_revision(revision)?;
        self.enqueue(egress)?;
        if allowed {
            self.command_files.approved();
        }
        let revision = match self
            .journal
            .transition_permission(&intent, ServerRequestState::ResponseQueued, now_millis)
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
        let pending = self
            .pending_permissions
            .iter_mut()
            .find(|pending| &pending.intent.request_id == request_id)
            .ok_or(AdapterPumpError::TeardownRequired(
                TeardownReason::PermissionStateMismatch,
            ))?;
        pending.settles_as = Some(settles_as);
        self.publish_revision(revision)
    }
}
