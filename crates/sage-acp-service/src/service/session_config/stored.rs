use sage_acp_core::SnapshotRecorder;
use sage_acp_protocol::{
    contract::SageAgentSessionId,
    scheduler::RuntimeOwner,
    session_config::{ConfigMutation, SessionConfig},
};
use sage_acp_store::{
    SessionConfigNotice, clear_session_config_notice, load_session_config_notices,
    record_session_config_choice, restored_session_config, save_session_config_snapshot,
    stored_session_config_only,
};
use sage_db::error::SqliteResultExt;

use super::AcpService;

#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    NotOffered,
    Live,
    Foreign,
    Store,
}

impl AcpService {
    pub(in crate::service) fn session_config_snapshot_recorder(&self) -> SnapshotRecorder {
        let database = self.database.clone();
        std::sync::Arc::new(move |owner: &RuntimeOwner, config: &SessionConfig| {
            let saved = database.write_connection().and_then(|connection| {
                save_session_config_snapshot(
                    &connection,
                    &owner.session_id,
                    config,
                    sage_core::time::now_millis(),
                )
                .db()
            });
            if let Err(error) = saved {
                tracing::warn!(?error, "session config snapshot was not stored");
            }
        })
    }

    pub(in crate::service) fn restored_session_config(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfig> {
        restored_session_config(&self.database.read_connection(), session)
            .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
            .ok()
            .flatten()
    }

    pub(in crate::service) fn stored_choices_view(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfig> {
        stored_session_config_only(&self.database.read_connection(), session)
            .inspect_err(|error| tracing::warn!(?error, "stored session config was not read"))
            .ok()
            .flatten()
    }

    pub(in crate::service) fn session_config_notice(
        &self,
        session: &SageAgentSessionId,
    ) -> Option<SessionConfigNotice> {
        load_session_config_notices(&self.database.connection(), session)
            .inspect_err(|error| tracing::warn!(?error, "session config notice was not read"))
            .ok()
            .flatten()
    }

    pub fn queue_session_config_choice(
        &self,
        session: &SageAgentSessionId,
        runtime: Option<&RuntimeOwner>,
        choice: &ConfigMutation,
    ) -> Result<(), QueueError> {
        let lane = runtime.and_then(|owner| self.lane_for(owner).zip(Some(owner)));
        if lane
            .as_ref()
            .is_some_and(|(lane, owner)| lane.runtime.config.live_snapshot(owner).is_some())
        {
            return Err(QueueError::Live);
        }
        let shown = self
            .restored_session_config(session)
            .ok_or(QueueError::NotOffered)?;
        let offered = match choice {
            ConfigMutation::Mode(mode) => shown.validate_mode(mode.as_str()),
            ConfigMutation::Option { config_id, value } => {
                shown.validate_value(config_id.as_str(), value)
            }
        };
        offered.map_err(|_| QueueError::NotOffered)?;
        if let Some((lane, owner)) = &lane {
            lane.runtime
                .config
                .rearm_restore(owner, std::slice::from_ref(choice));
        }
        let stored = self.database.write_connection().and_then(|mut connection| {
            let transaction = connection.transaction().db()?;
            if !sage_acp_store::runs_next_send(&transaction, session).db()? {
                return Ok(None);
            }
            clear_session_config_notice(&transaction, session, choice).db()?;
            let written = record_session_config_choice(
                &transaction,
                session,
                choice,
                sage_core::time::now_millis(),
            )
            .db()?;
            transaction.commit().db()?;
            Ok(Some(written))
        });
        match stored {
            Ok(Some(true)) => Ok(()),
            Ok(None) => Err(QueueError::Foreign),
            Ok(Some(false)) | Err(_) => Err(QueueError::Store),
        }
    }
}
