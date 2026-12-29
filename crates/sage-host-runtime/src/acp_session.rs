//! Session reuse planning, cold-to-warm activation, and model/effort selection.

use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::{Residency, SessionState};
use sage_acp_protocol::session_config::{
    ConfigId, ConfigMutation, ConfigOption, ConfigValue, SessionConfig,
};
use sage_acp_service::{AdmittedBindingRecord, BindingProjectRoot};
use sage_acp_store::{AcpChatPage, SessionProjection};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;
use sage_host_protocol::event::HostEvent;
use sage_project::ProjectRootAcquisitionError;

use crate::live_config::{Choice, Offer, choose, offer, wanted};
use crate::local_engine::LocalHostEngine;

pub use crate::engine_dto_types::SaveFirst;
pub(crate) use crate::engine_dto_types::{ColdActivateRequest, DirectProjectRoots};

pub(crate) enum ColdActivateError {
    Setup(AppError),
    Session(sage_acp_service::CodexSessionError),
}

impl From<AppError> for ColdActivateError {
    fn from(error: AppError) -> Self {
        Self::Setup(error)
    }
}

impl ColdActivateError {
    pub(crate) fn report(self, engine: &LocalHostEngine, binding: &BindingId) -> AppError {
        match self {
            Self::Setup(error) => error,
            Self::Session(error) => format_activation_error(engine, binding.as_str(), error),
        }
    }
}

pub const FORGETS_EARLIER_MESSAGES: &str =
    " started a new conversation in this chat and does not remember the messages before it.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionReusePlan {
    StartNew,
    SwitchHead,
    ReuseHot {
        session_id: SageAgentSessionId,
        runtime_epoch: RuntimeEpoch,
        existing_model_id: Option<String>,
    },
    ActivateCold {
        session_id: SageAgentSessionId,
        runtime_epoch: RuntimeEpoch,
        existing_model_id: Option<String>,
    },
    Busy,
}

pub fn same_binding(a: &str, b: &str) -> bool {
    sage_acp_service::canonical_access_binding_key(a)
        == sage_acp_service::canonical_access_binding_key(b)
}

pub fn plan_session_reuse(
    current: Option<&SessionProjection>,
    requested_binding_id: &str,
) -> SessionReusePlan {
    let Some(session) = current else {
        return SessionReusePlan::StartNew;
    };
    if !same_binding(session.binding_id.as_str(), requested_binding_id) {
        return SessionReusePlan::SwitchHead;
    }
    let existing_model_id = session.model_id.as_ref().map(|m| m.as_str().to_owned());
    match (session.residency, session.state) {
        (Residency::Hot, SessionState::Ready | SessionState::Active) => {
            match session.runtime_epoch {
                Some(runtime_epoch) => SessionReusePlan::ReuseHot {
                    session_id: session.id.clone(),
                    runtime_epoch,
                    existing_model_id,
                },
                None => SessionReusePlan::Busy,
            }
        }
        (Residency::Cold, SessionState::Created | SessionState::Ready) => {
            match session.runtime_epoch.or(session.next_runtime_epoch) {
                Some(runtime_epoch) => SessionReusePlan::ActivateCold {
                    session_id: session.id.clone(),
                    runtime_epoch,
                    existing_model_id,
                },
                None => SessionReusePlan::Busy,
            }
        }
        (_, SessionState::Starting | SessionState::Recovering | SessionState::Closing) => {
            SessionReusePlan::Busy
        }
        (_, SessionState::Closed | SessionState::Failed | SessionState::Incompatible) => {
            SessionReusePlan::SwitchHead
        }
        _ => SessionReusePlan::Busy,
    }
}

pub(crate) fn plan_page_session_reuse(page: &AcpChatPage, binding_id: &str) -> SessionReusePlan {
    plan_session_reuse(page.current_session(), binding_id)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ModelSelection {
    Current,
    PendingUnreported,
    NotOffered,
    DefaultUnknown,
    Change(ConfigMutation),
}

#[derive(Debug, PartialEq, Eq)]
pub enum EffortSelection {
    Current,
    PendingUnreported,
    NoLevels,
    NotOffered,
    Change(ConfigMutation),
}

pub const DEFAULT_MODEL_UNKNOWN: &str = "This chat can't go back to the agent's default model. Choose a model by name, or start a new thread.";

pub fn select_model_option(
    config: &SessionConfig,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> ModelSelection {
    let Some(requested) = wanted(requested_model) else {
        return ModelSelection::Current;
    };
    let agents_own = requested == ModelOption::AGENTS_OWN;
    let option = match offer(config, |key| key == "model") {
        Offer::Option(option) => option,
        Offer::Unreported => return ModelSelection::PendingUnreported,
        Offer::Missing if agents_own || existing_model_id == Some(requested) => {
            return ModelSelection::Current;
        }
        Offer::Missing => return ModelSelection::NotOffered,
    };
    let target = match default_choice(config, option) {
        _ if !agents_own => requested,
        Some(default) => default,
        None => return ModelSelection::DefaultUnknown,
    };
    match choose(config, option, target) {
        Choice::Current => ModelSelection::Current,
        Choice::NotOffered => ModelSelection::NotOffered,
        Choice::Change(mutation) => ModelSelection::Change(mutation),
    }
}

fn is_effort_key(key: &str) -> bool {
    matches!(key, "effort" | "thought_level")
}

pub fn select_effort_option(config: &SessionConfig, effort: Option<&str>) -> EffortSelection {
    let explicit = wanted(effort);
    let option = match offer(config, is_effort_key) {
        Offer::Option(option) => option,
        Offer::Unreported => return EffortSelection::PendingUnreported,
        Offer::Missing if explicit.is_some() => return EffortSelection::NoLevels,
        Offer::Missing => return EffortSelection::Current,
    };
    let Some(target) = explicit.or_else(|| default_choice(config, option)) else {
        return EffortSelection::Current;
    };
    match choose(config, option, target) {
        Choice::Current => EffortSelection::Current,
        Choice::NotOffered => EffortSelection::NotOffered,
        Choice::Change(mutation) => EffortSelection::Change(mutation),
    }
}

pub(crate) fn invalid_request(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

fn default_choice<'a>(config: &SessionConfig, option: &'a ConfigOption) -> Option<&'a str> {
    let default = option.default_value.as_ref().map(|value| value.as_str());
    default.or_else(|| {
        let value = ConfigId::new("value", "default").ok()?;
        let value = ConfigValue::Select { value };
        let offered = config.validate_value(option.id.as_str(), &value).is_ok();
        offered.then_some("default")
    })
}

pub(crate) fn format_activation_error(
    engine: &LocalHostEngine,
    binding_id: &str,
    err: sage_acp_service::CodexSessionError,
) -> AppError {
    engine.emit(HostEvent::HarnessesUpdated);
    let raw_error = format!("{err:?}");
    let lowered = raw_error.to_ascii_lowercase();
    let quotes_agent = matches!(err, sage_acp_service::CodexSessionError::AgentEnded { .. });
    let looks_like_auth = ["auth", "sign", "login"]
        .iter()
        .any(|word| lowered.contains(word));
    if !quotes_agent
        && let Some((name, sign_in)) = engine
            .harness_of(binding_id)
            .and_then(|h| h.sign_in.map(|sign_in| (h.name, sign_in)))
        && (looks_like_auth
            || sign_in
                .offered_methods
                .as_ref()
                .is_some_and(|m| !m.is_empty()))
    {
        let why = if sage_process::desktop::runs_on_the_desktop() {
            String::new()
        } else {
            format!(" {}", sign_in.hint)
        };
        return AppError::InvalidRequest(format!(
            "{name} needs sign-in. Sign in from Settings, Harnesses, then try again.{why}"
        ));
    }
    tracing::warn!(binding_id, %raw_error, "activate session failed");
    AppError::InvalidRequest(err.user_message())
}

impl LocalHostEngine {
    pub(crate) fn load_page_after_recovery(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
    ) -> AppResult<AcpChatPage> {
        let load = || self.fresh_page(project_id, chat_id);
        let page = load()?;
        let recovered = page
            .current_owner()
            .is_some_and(|owner| self.inner.acp.recover_failed_session(&owner));
        if recovered { load() } else { Ok(page) }
    }

    pub(crate) fn admit_project_root(
        &self,
        admitted: &AdmittedBindingRecord<'_>,
        project_id: &SageProjectId,
    ) -> AppResult<(DirectProjectRoots, BindingProjectRoot)> {
        let roots = DirectProjectRoots {
            project_id: project_id.clone(),
            generation: ProjectGeneration::new(1).map_err(invalid_request)?,
        };
        let root = admitted
            .project_root(self.database(), &roots)
            .map_err(|e| {
                tracing::warn!(raw_error = ?e, "project root admission failed");
                match e {
                    ProjectRootAcquisitionError::SeveralFolders => invalid_request(e),
                    _ => invalid_request(
                        "The folder of this chat is gone or can't be opened. Put it back, or start a new thread in another project.",
                    ),
                }
            })?;
        Ok((roots, root))
    }

    pub(crate) async fn resolve_binding_or_heal(
        &self,
        binding: &BindingId,
    ) -> AppResult<AdmittedBindingRecord<'_>> {
        if let Ok(record) = self.inner.acp.resolve_session_binding(binding) {
            return Ok(record);
        }
        let engine = self.clone();
        let _ = tokio::task::spawn_blocking(move || engine.rediscover_harnesses_blocking()).await;
        self.inner.acp.resolve_session_binding(binding).map_err(|e| {
            tracing::warn!(binding_id = binding.as_str(), raw_error = ?e, "binding unavailable");
            invalid_request(
                "The selected harness is unavailable. Check Settings, Harnesses and try again.",
            )
        })
    }
}
