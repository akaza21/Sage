use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::{
    contract::ProjectionRevision, intent::CapabilitySnapshotV1, scheduler::RuntimeOwner,
};
use sage_acp_store::StoreError;

use super::AcpService;

pub(super) fn keys(owner: &RuntimeOwner) -> (&str, &str, &str) {
    (
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
    )
}

impl AcpService {
    pub(super) fn publish(&self, owner: &RuntimeOwner, revision: ProjectionRevision) {
        let _ = self
            .publisher
            .publish_committed(ProjectionChangedV1::for_owner(owner, revision));
    }

    pub(super) fn stored_capabilities(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Option<CapabilitySnapshotV1>, StoreError> {
        let (project, chat, session) = keys(owner);
        sage_acp_store::session_capabilities_json(&self.database, session, project, chat)?
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(|_| StoreError::Corrupt("session capabilities"))
    }

    pub(super) fn session_capabilities(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<CapabilitySnapshotV1> {
        let (project, chat, session) = keys(owner);
        let json = sage_acp_store::external_session_capabilities_json(
            &self.database,
            project,
            chat,
            session,
        );
        serde_json::from_str(&json.ok()??).ok()
    }
}
