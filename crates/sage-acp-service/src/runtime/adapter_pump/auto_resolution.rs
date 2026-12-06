use crate::bindings::adapter::{HarnessAdapter, ResourceMapper};
use sage_acp_protocol::lifecycle::ServerRequestState;

use super::{
    AdapterPump,
    batch_journal::{AdapterBatchJournal, PumpJournalError},
    error::AdapterPumpError,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(crate) fn next_auto_resolution_deadline_millis(&self) -> Option<i64> {
        self.pending_permissions
            .iter()
            .filter(|pending| pending.settles_as.is_none())
            .filter_map(|pending| pending.auto_resolve_at_millis)
            .min()
    }

    pub(crate) async fn auto_resolve_due(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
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
            Err(PumpJournalError::Rejected) => return Ok(false),
            Err(error @ PumpJournalError::CommitUnknown) => {
                self.teardown = true;
                return Err(AdapterPumpError::Journal(error));
            }
        }
        self.resolve_permission(
            &intent.request_id,
            sage_acp_protocol::permissions::PermissionDecision::DENY,
            now_millis,
        )
        .await?;
        Ok(true)
    }
}
