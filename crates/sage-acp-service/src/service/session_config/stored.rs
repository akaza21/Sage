use sage_acp_core::SnapshotRecorder;
use sage_acp_protocol::{
    contract::SageAgentSessionId, scheduler::RuntimeOwner, session_config::SessionConfig,
};
use sage_acp_store::{
    SessionConfigNotice, load_session_config_notices, restored_session_config,
    save_session_config_snapshot, stored_session_config_only,
};

use super::AcpService;

#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    NotOffered,
    Live,
    Foreign,
    Store,
}

pub(super) fn read<T>(stored: Result<Option<T>, impl std::fmt::Debug>) -> Option<T> {
    stored
        .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
        .ok()
        .flatten()
}

impl AcpService {
    pub(in crate::service) fn session_config_snapshot_recorder(&self) -> SnapshotRecorder {
        let database = self.database.clone();
        std::sync::Arc::new(move |owner: &RuntimeOwner, config: &SessionConfig| {
            let saved = save_session_config_snapshot(
                &database,
                &owner.session_id,
                config,
                sage_core::time::now_millis(),
            );
            if let Err(error) = saved {
                tracing::warn!(?error, "session config snapshot was not stored");
            }
        })
    }

    pub(in crate::service) fn restored_session_config(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfig> {
        read(restored_session_config(&self.database, session))
    }

    pub(in crate::service) fn stored_choices_view(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfig> {
        read(stored_session_config_only(&self.database, session))
    }

    pub(in crate::service) fn session_config_notice(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfigNotice> {
        read(load_session_config_notices(&self.database, session))
    }
}
