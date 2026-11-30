//! Conversation rewind for cold (parked/reopened) `on_resume` sessions.
//!
//! When a harness applies conversation cuts on its next launch (`on_resume`),
//! rewinding a parked or reopened chat does not need a live subprocess: the
//! cut is resolved from durable history, staged, recorded in SQLite, and
//! applied automatically when the next turn resumes the session.

use super::{AcpService, SessionControlError};
use crate::acp::{
    ipc::ProjectionChangedV1,
    store::{StoreError, TurnUndoneCommand},
};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{BindingId, CapabilitySnapshotV1, RewindTargets},
};

const COLD_REWIND_SUMMARY: &str = "Conversation undone; files unchanged";

impl AcpService {
    /// Rewinds a cold `on_resume` session before `before` without spawning a
    /// live harness process. Files remain untouched; the next prompt launch
    /// resumes from the recorded cut point (or starts fresh if the first turn
    /// was undone).
    pub(crate) fn rewind_conversation_cold(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
        before: SageTurnId,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        self.rewind_conversation_cold_with(
            project_id,
            chat_id,
            session_id,
            before,
            |binding, external, turn| {
                self.resolve_session_binding(binding)
                    .map_err(|_| "The conversation transcript is unavailable.".to_owned())?
                    .undo_cut(external, turn)
                    .map_err(|error| error.to_string())
            },
        )
    }

    pub(super) fn rewind_conversation_cold_with<E: std::fmt::Display>(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
        before: SageTurnId,
        resolve_cut: impl FnOnce(&BindingId, &str, &str) -> Result<Option<String>, E>,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        let connection = self.database.connection();
        crate::acp::store::turn_undo::intent::ensure_settled(
            &connection,
            project_id.as_str(),
            chat_id.as_str(),
        )
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;

        let (caps_json, binding, external): (String, String, String) = connection
            .query_row(
                "SELECT capabilities_json, binding_id, external_session_id
                 FROM agent_sessions
                 WHERE project_id=?1 AND chat_id=?2 AND id=?3",
                rusqlite::params![project_id.as_str(), chat_id.as_str(), session_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|_| SessionControlError::Unavailable)?;

        let capabilities: CapabilitySnapshotV1 =
            serde_json::from_str(&caps_json).map_err(|_| SessionControlError::Unavailable)?;
        let offer = capabilities.rewind;
        if !offer.effects.conversation
            || !offer.on_resume
            || offer.targets == RewindTargets::LatestTurn
        {
            return Err(SessionControlError::Unavailable);
        }

        // Validate target eligibility and collect the exact visible suffix before writing.
        let rewind_turns = crate::acp::store::rewind::suffix(
            &connection,
            project_id.as_str(),
            chat_id.as_str(),
            session_id.as_str(),
            before.as_str(),
        )
        .map_err(|error| match error {
            StoreError::RewindUnavailable { reason } => {
                SessionControlError::Refused(SafeText::new("controlSummary", reason).ok())
            }
            _ => SessionControlError::Unavailable,
        })?;

        let latest_epoch: i64 = connection
            .query_row(
                "SELECT MAX(e) FROM (
                    SELECT COALESCE(MAX(runtime_epoch), 0) AS e FROM turns WHERE session_id=?1
                    UNION ALL
                    SELECT COALESCE(MAX(runtime_epoch), 0) AS e FROM session_runtime_epochs WHERE session_id=?1
                )",
                [session_id.as_str()],
                |row| row.get(0),
            )
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        drop(connection);

        let runtime_epoch = RuntimeEpoch::new(u64::try_from(latest_epoch.max(1)).unwrap_or(1))
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        let binding = BindingId::new("bindingId", binding)
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        let cut_at = resolve_cut(&binding, &external, before.as_str()).map_err(|error| {
            SessionControlError::Refused(SafeText::new("controlSummary", error.to_string()).ok())
        })?;
        // Cold on_resume rewinds perform no native subprocess IO, so recording
        // the undo directly in one SQLite transaction is already atomic.
        let command = TurnUndoneCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch,
            turn_id: before,
            rewind_turns,
            harness_reverted: false,
            cut_at,
            now_millis: sage_core::time::now_millis(),
        };
        let recorded = self
            .database
            .write_connection()
            .ok()
            .and_then(|mut write| crate::acp::store::record_turn_undone(&mut write, &command).ok())
            .ok_or(SessionControlError::RecoveryRequired(None))?;

        if let Some(projection_revision) = recorded.published {
            let _ = self.publisher.publish_committed(ProjectionChangedV1 {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                projection_revision,
                child_projection_epoch: 0,
            });
        }

        Ok(SafeText::new("controlSummary", COLD_REWIND_SUMMARY).ok())
    }
}
