//! Child subagent transcripts and background terminals/activities for `apps/sage-gpui`.

use sage_acp_core::{BackgroundTerminal, NativeRpcReply, SessionControlError, TerminalAction};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_control::SessionControl;
use sage_acp_service::{ChildTranscriptRead, ChildTranscriptReadError, TerminalsError};
use sage_acp_store::ChildTranscriptScope;
use sage_core::error::AppResult;

use super::BackendRuntime;

impl BackendRuntime {
    /// Reads a subagent's full read-only child transcript by resolving the native
    /// `parent_thread_id` (`external_session_id`) from `acp_child_thread_bindings`.
    pub fn read_child_transcript(
        &self,
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let parent_thread_id = sage_acp_store::child_thread_parent_id(
            &self.inner.database,
            &item_id,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            owner.runtime_epoch.get() as i64,
            &child_thread_id,
        )
        .map_err(|_| ChildTranscriptReadError::Unavailable)?
        .ok_or(ChildTranscriptReadError::Unavailable)?;
        let scope = ChildTranscriptScope {
            owner,
            item_id,
            parent_thread_id,
            child_thread_id,
        };
        self.inner.acp.read_child_transcript(scope)
    }

    /// Stops a running harness background activity (e.g. Claude background task) via `SessionControl`,
    /// resolving the UI view key back to the harness's native `ExternalId` inside Rust.
    pub fn stop_session_activity(&self, owner: RuntimeOwner, activity_key: &str) -> AppResult<()> {
        let invalid = |m: String| sage_core::error::AppError::InvalidRequest(m);
        let activity_id = sage_acp_store::session_activity_id(
            &self.inner.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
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

    /// Asks the running chat of this agent about its MCP servers.
    pub fn control_mcp_servers(
        &self,
        harness_id: &str,
        control: SessionControl,
    ) -> Result<NativeRpcReply, String> {
        self.harness_definitions()
            .into_iter()
            .find(|harness| harness.id == harness_id)
            .and_then(|harness| {
                self.inner
                    .acp
                    .control_binding(harness.binding_id.as_deref()?, control)
            })
            .ok_or("Send a message in a chat with this agent, then refresh.")?
            .map_err(|error| match error {
                SessionControlError::Refused(Some(reason)) => reason.as_str().to_owned(),
                SessionControlError::Refused(None) => "This agent doesn't answer that.".into(),
                SessionControlError::Unavailable => "The agent is busy. Try again shortly.".into(),
                SessionControlError::Late => {
                    "No answer yet. An MCP server may still be starting. Refresh in a moment."
                        .into()
                }
                _ => "The agent did not answer. Try again.".into(),
            })
    }

    /// Queries or stops active harness background terminals (used by Overview `Background Tasks`).
    pub fn background_terminals(
        &self,
        owner: RuntimeOwner,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        self.inner.acp.background_terminals(owner, action)
    }
}
