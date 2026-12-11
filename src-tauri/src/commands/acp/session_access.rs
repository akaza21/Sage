use crate::state::AppState;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::AcpIpcError;

use super::errors::safe_message;
use super::helpers::durable_binding_id;
use super::session_config::map_config_error;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::{
    contract::{RequiredText, SageAgentSessionId, SageChatId},
    session_config::{ConfigIntent, ModeSelection, SessionConfigOverlay},
};
use sage_acp_runtime::HostError;
use sage_acp_service::{AcpService, resolve_turn_mode_for_binding, session_mode_for_binding};
use serde::{Deserialize, Serialize};

pub(crate) mod chat;
mod native_confirm;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ChatAccessRequest {
    pub session_id: SageAgentSessionId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ChooseChatAccessRequest {
    pub session_id: SageAgentSessionId,
    pub mode: SessionAccessMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GrantChatAccessRequest {
    pub session_id: SageAgentSessionId,
    pub mode: SessionAccessMode,
    pub confirm_token: RequiredText<64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ChatDraftAccessRequest {
    pub chat_id: SageChatId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SetChatDraftAccessRequest {
    pub chat_id: SageChatId,
    pub binding_id: RequiredText<256>,
    pub mode: Option<SessionAccessMode>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccessConfirmation {
    pub confirm_token: String,
    pub expires_in_ms: i64,
}

fn access_unreadable() -> AcpIpcError {
    AcpIpcError::RecoveryRequired {
        message: safe_message("Session access mode could not be loaded; reload Sage."),
    }
}

fn default_binding_key(binding_id: &str) -> &str {
    sage_acp_service::canonical_access_binding_key(binding_id)
}

pub(super) fn turn_access_mode(
    state: &AppState,
    binding_id: &str,
    session_id: &SageAgentSessionId,
) -> Result<SessionAccessMode, AcpIpcError> {
    let chat = session_chat_access(state, session_id)?;
    let defaults = state
        .settings
        .session_access_modes()
        .map_err(|_| access_unreadable())?;
    let default = defaults
        .get(binding_id)
        .or_else(|| defaults.get(default_binding_key(binding_id)))
        .copied();
    let resolved =
        resolve_turn_mode_for_binding(state.acp.binding_registry(), binding_id, chat, default)
            .ok_or_else(|| AcpIpcError::InvalidRequest {
                message: safe_message("Choose a supported access mode before sending."),
            })?;
    if let Some(downgrade) = resolved.downgrade {
        tracing::warn!(
            session_id = session_id.as_str(),
            binding_id,
            chosen = ?downgrade.chosen,
            applied = ?downgrade.applied,
            reason = ?downgrade.reason,
            "Session access mode downgraded from requested choice"
        );
    }
    Ok(resolved.applied)
}

pub(crate) fn harness_turn_grant(
    state: &AppState,
    owner: &RuntimeOwner,
) -> Option<(SessionAccessMode, Option<&'static str>)> {
    let binding = durable_binding_id(state, &owner.session_id).ok()?;
    let mode = turn_access_mode(state, binding.as_str(), &owner.session_id).ok()?;
    let native = session_mode_for_binding(state.acp.binding_registry(), binding.as_str(), mode);
    Some((mode, native))
}

pub(super) fn session_chat_access(
    state: &AppState,
    session_id: &SageAgentSessionId,
) -> Result<Option<SessionAccessMode>, AcpIpcError> {
    carry_chat_access(state, session_id)?;
    state
        .settings
        .chat_access(session_id.as_str())
        .map_err(|_| access_unreadable())
}

pub(super) fn carry_chat_access(
    state: &AppState,
    session_id: &SageAgentSessionId,
) -> Result<(), AcpIpcError> {
    let mut chain = vec![session_id.clone()];
    let mut resolved = false;
    while chain.len() <= sage_core::limits::LIMITS.durable.sessions_per_chat as usize {
        let last = chain.last().expect("the chain starts with the session");
        let held = state
            .settings
            .chat_access(last.as_str())
            .map_err(|_| access_unreadable())?;
        let earlier = match held {
            Some(_) => None,
            None => sage_acp_store::preceding_session(&state.database, last)
                .map_err(|_| access_unreadable())?,
        };
        let Some(earlier) = earlier else {
            resolved = true;
            break;
        };
        chain.push(earlier);
    }
    if !resolved {
        return Err(access_unreadable());
    }
    let now = sage_core::time::now_millis();
    if let Some(root_session) = chain.last()
        && state
            .settings
            .chat_access(root_session.as_str())
            .map_err(|_| access_unreadable())?
            .is_none()
        && let Some((chat_id, binding_id)) =
            sage_acp_store::session_chat_and_binding(&state.database, root_session)
                .map_err(|_| access_unreadable())?
    {
        match state
            .settings
            .seed_session_from_draft_access(&chat_id, root_session.as_str(), &binding_id, now)
            .map_err(|_| access_unreadable())?
        {
            sage_workbench_store::DraftSeedOutcome::RequiresConfirmation(mode) => {
                tracing::info!(
                    session_id = root_session.as_str(),
                    binding_id,
                    ?mode,
                    "Permissive draft access kept pending native confirmation"
                );
            }
            sage_workbench_store::DraftSeedOutcome::Applied(_)
            | sage_workbench_store::DraftSeedOutcome::AlreadySet
            | sage_workbench_store::DraftSeedOutcome::None => {}
        }
    }
    for pair in chain.windows(2).rev() {
        state
            .settings
            .carry_chat_access(pair[1].as_str(), pair[0].as_str(), now)
            .map_err(|_| access_unreadable())?;
    }
    Ok(())
}

pub(super) fn select_turn_access(
    state: &AppState,
    binding_id: &str,
    owner: RuntimeOwner,
) -> Result<SessionAccessMode, AcpIpcError> {
    let mode = turn_access_mode(state, binding_id, &owner.session_id)?;
    select_session_mode(state, owner, binding_id, mode)?;
    Ok(mode)
}

pub(super) trait SessionModeHost {
    fn live_config(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay>;
    fn configure(&self, intent: ConfigIntent) -> Result<(), HostError>;
}

impl SessionModeHost for AcpService {
    fn live_config(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        self.live_session_config(owner)
    }
    fn configure(&self, intent: ConfigIntent) -> Result<(), HostError> {
        self.configure_session(intent)
    }
}

pub(super) fn select_session_mode(
    state: &AppState,
    owner: RuntimeOwner,
    binding_id: &str,
    mode: SessionAccessMode,
) -> Result<(), AcpIpcError> {
    let native = session_mode_for_binding(state.acp.binding_registry(), binding_id, mode);
    apply_session_mode(&state.acp, owner, binding_id, mode, native)
}

pub(super) fn apply_session_mode(
    host: &impl SessionModeHost,
    owner: RuntimeOwner,
    binding_id: &str,
    mode: SessionAccessMode,
    native: Option<&'static str>,
) -> Result<(), AcpIpcError> {
    let session_id = owner.session_id.clone();
    let Some(native) = native else {
        record_turn_access(&session_id, binding_id, mode, None, None);
        return Ok(());
    };
    let overlay = host
        .live_config(&owner)
        .filter(|overlay| !overlay.removed)
        .ok_or_else(|| AcpIpcError::InvalidRequest {
            message: safe_message(
                "This session has not reported its permission modes yet. Try again in a moment.",
            ),
        })?;
    let (previous, mutation) = match overlay.config.select_mode(native) {
        ModeSelection::Current => {
            record_turn_access(&session_id, binding_id, mode, Some(native), Some(native));
            return Ok(());
        }
        ModeSelection::NotOffered => {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message(
                    "This session does not offer the chosen access mode. Choose another one.",
                ),
            });
        }
        ModeSelection::Change { previous, mutation } => (previous, mutation),
    };
    host.configure(ConfigIntent {
        owner,
        expected_config_revision: overlay.config_revision,
        mutation,
    })
    .map_err(map_config_error)?;
    record_turn_access(
        &session_id,
        binding_id,
        mode,
        Some(native),
        previous.as_deref(),
    );
    Ok(())
}

fn record_turn_access(
    session_id: &SageAgentSessionId,
    binding_id: &str,
    mode: SessionAccessMode,
    session_mode: Option<&str>,
    previous_mode: Option<&str>,
) {
    let switched = session_mode.is_some() && session_mode != previous_mode;
    if mode.runs_unasked() {
        tracing::warn!(
            session_id = session_id.as_str(),
            binding_id,
            ?mode,
            session_mode,
            previous_mode,
            switched,
            "Permissive access mode for this turn"
        );
    } else if switched {
        tracing::info!(
            session_id = session_id.as_str(),
            binding_id,
            ?mode,
            session_mode,
            previous_mode,
            "Access mode selected for this turn"
        );
    }
}

#[cfg(test)]
#[path = "session_access_tests.rs"]
mod tests;
