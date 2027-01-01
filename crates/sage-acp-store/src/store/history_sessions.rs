use rusqlite::params;

use crate::projection::SessionProjection;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    intent::{BindingId, CapabilitySnapshotV1, ModelId},
    lifecycle::{Residency, SessionState},
};

use super::{
    StoreError, StoredName,
    facts::{entity_revision_from_i64, nonnegative, parse, positive, projection_from_i64},
    rows::{Rows, row},
};

pub(super) fn load_sessions(
    connection: &rusqlite::Connection,
    project: &SageProjectId,
    chat: &SageChatId,
) -> Result<Vec<SessionProjection>, StoreError> {
    let mut rows: Vec<SessionRow> = connection.cached_rows(
        "SELECT s.id,s.ordinal,s.binding_id,s.model_id,s.state,s.residency,
                (SELECT MAX(e.runtime_epoch) FROM session_runtime_epochs e
                 WHERE e.session_id=s.id AND e.state IN ('starting','running','terminating')),
                (SELECT MAX(e.runtime_epoch) FROM session_runtime_epochs e WHERE e.session_id=s.id),
                s.capabilities_json,s.revision,s.projection_revision,s.legacy,s.resumes_session_id
         FROM agent_sessions s WHERE s.project_id=?1 AND s.chat_id=?2 ORDER BY s.ordinal DESC,id DESC LIMIT 32",
        params![project.as_str(), chat.as_str()],
    )?;
    rows.reverse();
    rows.into_iter().map(SessionRow::project).collect()
}

row! {
    struct SessionRow {
        id: String,
        ordinal: i64,
        binding_id: String,
        model_id: Option<String>,
        state: String,
        residency: String,
        live_epoch: Option<i64>,
        latest_epoch: Option<i64>,
        capabilities_json: String,
        revision: i64,
        projection_revision: i64,
        legacy: bool,
        resumes_session_id: Option<String>,
    }
}

impl SessionRow {
    fn project(self) -> Result<SessionProjection, StoreError> {
        let state = SessionState::stored(&self.state)?;
        let residency = Residency::stored(&self.residency)?;
        let epoch = |value| positive(value, RuntimeEpoch::new, "runtime epoch");
        let runtime_epoch = self.live_epoch.map(epoch).transpose()?;
        let starts_next = runtime_epoch.is_none()
            && residency == Residency::Cold
            && matches!(state, SessionState::Created | SessionState::Ready);
        let latest = self.latest_epoch.unwrap_or(0);
        let next_runtime_epoch = starts_next
            .then(|| epoch(latest.checked_add(1).ok_or(StoreError::CounterExhausted)?))
            .transpose()?;
        let binding_id = BindingId::new("bindingId", self.binding_id)
            .map_err(|_| StoreError::Corrupt("binding id"))?;
        let capabilities = serde_json::from_str::<CapabilitySnapshotV1>(&self.capabilities_json)
            .map_err(|_| StoreError::Corrupt("capabilities"))?;
        let resumes_session_id = self
            .resumes_session_id
            .map(|id| parse(id, SageAgentSessionId::parse, "resumes session id"))
            .transpose()?;
        Ok(SessionProjection {
            id: parse(self.id, SageAgentSessionId::parse, "session id")?,
            ordinal: nonnegative(self.ordinal, "session ordinal")?,
            model_id: self
                .model_id
                .map(|id| ModelId::new("modelId", id))
                .transpose()
                .map_err(|_| StoreError::Corrupt("model id"))?,
            state,
            residency,
            runtime_epoch,
            next_runtime_epoch,
            permission_requests: permission_requests_supported(&binding_id, &capabilities),
            binding_id,
            capabilities,
            revision: entity_revision_from_i64(self.revision)?,
            projection_revision: projection_from_i64(self.projection_revision)?,
            legacy: self.legacy,
            resumes_session_id,
        })
    }
}

pub fn permission_requests_supported(
    binding_id: &BindingId,
    capabilities: &CapabilitySnapshotV1,
) -> bool {
    match binding_id.as_str() {
        "codex-app-server" => {
            sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
                capabilities.protocol_version.as_str(),
            ) && capabilities.active_turn_steer
                && sage_acp_core::CODEX_ASK_NATIVE_APPROVAL_PROVEN
        }
        "claude-agent-acp" | "claude-code-sdk" | "cursor-agent-acp" | "opencode-acp"
        | "gemini-cli-acp" => true,
        _ => false,
    }
}
