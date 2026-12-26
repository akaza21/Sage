use sage_acp_core::{AdapterCommand, AdapterEgress, HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{
    contract::SageServerRequestId, lifecycle::ServerRequestState, permissions::PermissionDecision,
};

use super::{
    AdapterPump,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::{AdapterPumpError, TeardownReason},
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub async fn resolve_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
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
                .position(|id| id == request_id)
                .ok_or(AdapterPumpError::Intent)?;
            self.withdrawn_permissions.remove(withdrawn);
            return Err(AdapterPumpError::PermissionWithdrawn);
        };
        if pending.settles_as.is_some() {
            return Err(AdapterPumpError::Intent);
        }
        if decision == PermissionDecision::Ask {
            return match sage_acp_core::resolve_later_permission(request_id, &decision, None) {
                Ok(None) => Ok(()),
                Ok(Some(_)) | Err(_) => Err(AdapterPumpError::Intent),
            };
        }
        let allowed = decision.resolves_allowed();
        let intent = pending.intent.clone();
        let egress = self.adapter.command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(intent.external_request_id.as_str())
                .map_err(|_| AdapterPumpError::Intent)?,
            decision,
        })?;
        self.commit_mandatory(&egress)?;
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
        let revision = self
            .journal
            .transition_permission(&intent, committed, now_millis)
            .await
            .map_err(|error| self.fail_journal(error))?;
        self.publish_revision(revision)?;
        self.enqueue(egress)?;
        if allowed {
            self.command_files.approved();
        }
        let revision = self
            .journal
            .transition_permission(&intent, ServerRequestState::ResponseQueued, now_millis)
            .await
            .map_err(|error| self.fail_journal(error))?;
        self.pending_permissions
            .iter_mut()
            .find(|pending| &pending.intent.request_id == request_id)
            .ok_or(AdapterPumpError::TeardownRequired(
                TeardownReason::PermissionStateMismatch,
            ))?
            .settles_as = Some(settles_as);
        self.publish_revision(revision)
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
        let settles_as = pending
            .settles_as
            .ok_or(AdapterPumpError::TeardownRequired(
                TeardownReason::PermissionStateMismatch,
            ))?;
        let revision = self
            .journal
            .transition_permission(&pending.intent, settles_as, now_millis)
            .await
            .map_err(|error| self.fail_journal(error))?;
        self.pending_permissions.swap_remove(index);
        self.publish_revision(revision)?;
        Ok(true)
    }

    pub fn next_auto_resolution_deadline_millis(&self) -> Option<i64> {
        self.pending_permissions
            .iter()
            .filter(|pending| pending.settles_as.is_none())
            .filter_map(|pending| pending.auto_resolve_at_millis)
            .min()
    }

    pub async fn auto_resolve_due(&mut self, now_millis: i64) -> Result<bool, AdapterPumpError> {
        self.ensure_live()?;
        let Some(pending) = self.pending_permissions.iter_mut().find(|pending| {
            pending.settles_as.is_none()
                && pending
                    .auto_resolve_at_millis
                    .is_some_and(|deadline| deadline <= now_millis)
        }) else {
            return Ok(false);
        };
        pending.auto_resolve_at_millis = None;
        let intent = pending.intent.clone();
        match self
            .journal
            .transition_permission(&intent, ServerRequestState::DeclinePending, now_millis)
            .await
        {
            Ok(revision) => self.publish_revision(revision)?,
            Err(PumpJournalError::Rejected(_)) => return Ok(false),
            Err(error) => return Err(self.fail_journal(error)),
        }
        self.resolve_permission(&intent.request_id, PermissionDecision::DENY, now_millis)
            .await?;
        Ok(true)
    }

    /// A refusal the harness must receive is recorded before it is queued.
    pub(super) fn commit_mandatory(
        &mut self,
        egress: &AdapterEgress,
    ) -> Result<(), AdapterPumpError> {
        if egress.token().is_mandatory()
            && self
                .adapter
                .commit_mandatory_egress(egress.token())
                .is_err()
        {
            return Err(self.tear_down(TeardownReason::MandatoryCommitFailed));
        }
        Ok(())
    }
}
