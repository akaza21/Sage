//! Child subagent transcripts and background terminals/activities for `apps/sage-gpui`.

use sage_acp_core::{BackgroundTerminal, TerminalAction};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_control::SessionControl;
use sage_acp_service::{ChildTranscriptRead, ChildTranscriptReadError, TerminalsError};
use sage_acp_store::ChildTranscriptScope;
use sage_core::error::AppResult;

use super::BackendRuntime;

/// Parameters for loading a subagent's read-only child transcript from `AcpService`.
#[derive(Debug, Clone, Copy)]
pub struct ChildTranscriptRequest<'a> {
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub session_id: &'a str,
    pub runtime_epoch: RuntimeEpoch,
    pub item_id: &'a str,
    pub child_thread_id: &'a str,
}

impl BackendRuntime {
    /// Reads a subagent's full read-only child transcript by resolving the native
    /// `parent_thread_id` (`external_session_id`) from `acp_child_thread_bindings`.
    pub fn read_child_transcript(
        &self,
        req: &ChildTranscriptRequest<'_>,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let owner = parse_owner(
            req.project_id,
            req.chat_id,
            req.session_id,
            req.runtime_epoch,
        )
        .ok_or(ChildTranscriptReadError::Unavailable)?;
        let parent_thread_id = sage_acp_store::child_thread_parent_id(
            &self.inner.database,
            req.item_id,
            req.project_id,
            req.chat_id,
            req.session_id,
            req.runtime_epoch.get() as i64,
            req.child_thread_id,
        )
        .map_err(|_| ChildTranscriptReadError::Unavailable)?
        .ok_or(ChildTranscriptReadError::Unavailable)?;
        let scope = ChildTranscriptScope {
            owner,
            item_id: req.item_id.to_owned(),
            parent_thread_id,
            child_thread_id: req.child_thread_id.to_owned(),
        };
        self.inner.acp.read_child_transcript(scope)
    }

    /// Stops a running harness background activity (e.g. Claude background task) via `SessionControl`,
    /// resolving the UI view key back to the harness's native `ExternalId` inside Rust.
    pub fn stop_session_activity(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        runtime_epoch: RuntimeEpoch,
        activity_key: &str,
    ) -> AppResult<()> {
        let invalid = |m: String| sage_core::error::AppError::InvalidRequest(m);
        let owner = parse_owner(project_id, chat_id, session_id, runtime_epoch)
            .ok_or_else(|| invalid("Invalid session owner.".into()))?;
        let activity_id = sage_acp_store::session_activity_id(
            &self.inner.database,
            project_id,
            chat_id,
            session_id,
            activity_key,
        )
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(|| invalid("Background activity is no longer running.".into()))?;
        self.inner
            .acp
            .control_session(owner, SessionControl::StopActivity { activity_id })
            .map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// Queries or stops active harness background terminals (used by Overview `Background Tasks`).
    pub fn background_terminals(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        runtime_epoch: RuntimeEpoch,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        let Some(owner) = parse_owner(project_id, chat_id, session_id, runtime_epoch) else {
            return Ok(Vec::new());
        };
        self.inner.acp.background_terminals(owner, action)
    }
}

fn parse_owner(
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    runtime_epoch: RuntimeEpoch,
) -> Option<RuntimeOwner> {
    Some(RuntimeOwner {
        project_id: SageProjectId::parse(project_id).ok()?,
        chat_id: SageChatId::parse(chat_id).ok()?,
        session_id: SageAgentSessionId::parse(session_id).ok()?,
        runtime_epoch,
    })
}
