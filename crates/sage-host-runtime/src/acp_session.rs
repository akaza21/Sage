//! Session reuse planning, cold-to-warm activation, and model/effort selection.

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::{Residency, SessionState};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{
    ConfigId, ConfigKind, ConfigMutation, ConfigValue, SessionConfig,
};
use sage_acp_service::AdmittedBindingRecord;
use sage_acp_store::{AcpChatPage, SessionProjection};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;

use crate::local_engine::LocalHostEngine;

pub use crate::engine_dto_types::SaveFirst;
pub(crate) use crate::engine_dto_types::{
    ColdActivateError, ColdActivateRequest, DirectProjectRoots,
};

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
    let current = page.current_session_id.as_ref();
    let mut sessions = page.sessions.as_slice().iter();
    plan_session_reuse(sessions.find(|s| Some(&s.id) == current), binding_id)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ModelSelection {
    Current,
    PendingUnreported,
    NotOffered,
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

pub fn select_model_option(
    config: &SessionConfig,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> ModelSelection {
    let Some(target) = requested_model.map(str::trim).filter(|m| !m.is_empty()) else {
        return ModelSelection::Current;
    };
    let Some(option) = config.config_options.as_slice().iter().find(|opt| {
        opt.category.as_ref().is_some_and(|c| c.as_str() == "model") || opt.id.as_str() == "model"
    }) else {
        if config
            .unreported
            .as_slice()
            .iter()
            .any(|id| id.as_str() == "model")
        {
            return ModelSelection::PendingUnreported;
        }
        return if existing_model_id == Some(target) {
            ModelSelection::Current
        } else {
            ModelSelection::NotOffered
        };
    };
    if let ConfigKind::Select { current_value, .. } = &option.kind
        && current_value.as_str() == target
    {
        return ModelSelection::Current;
    }
    let Ok(id) = ConfigId::new("value", target) else {
        return ModelSelection::NotOffered;
    };
    let value = ConfigValue::Select { value: id };
    if config.validate_value(option.id.as_str(), &value).is_err() {
        return ModelSelection::NotOffered;
    }
    ModelSelection::Change(ConfigMutation::Option {
        config_id: option.id.clone(),
        value,
    })
}

fn is_effort_key(key: &str) -> bool {
    matches!(key, "effort" | "thought_level")
}

pub fn select_effort_option(config: &SessionConfig, effort: Option<&str>) -> EffortSelection {
    let explicit = effort.map(str::trim).filter(|e| !e.is_empty());
    let Some(option) = config.config_options.as_slice().iter().find(|opt| {
        opt.category
            .as_ref()
            .is_some_and(|c| is_effort_key(c.as_str()))
            || is_effort_key(opt.id.as_str())
    }) else {
        if config
            .unreported
            .as_slice()
            .iter()
            .any(|id| is_effort_key(id.as_str()))
        {
            return EffortSelection::PendingUnreported;
        }
        return if explicit.is_some() {
            EffortSelection::NoLevels
        } else {
            EffortSelection::Current
        };
    };
    let target = match explicit {
        Some(eff) => eff,
        None => {
            if let Some(def) = option.default_value.as_ref() {
                def.as_str()
            } else if let Ok(def_id) = ConfigId::new("value", "default")
                && config
                    .validate_value(option.id.as_str(), &ConfigValue::Select { value: def_id })
                    .is_ok()
            {
                "default"
            } else {
                return EffortSelection::Current;
            }
        }
    };
    if let ConfigKind::Select { current_value, .. } = &option.kind
        && current_value.as_str() == target
    {
        return EffortSelection::Current;
    }
    let Ok(id) = ConfigId::new("value", target) else {
        return EffortSelection::NotOffered;
    };
    let value = ConfigValue::Select { value: id };
    if config.validate_value(option.id.as_str(), &value).is_err() {
        return EffortSelection::NotOffered;
    }
    EffortSelection::Change(ConfigMutation::Option {
        config_id: option.id.clone(),
        value,
    })
}

pub(crate) fn invalid_request(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

pub(crate) fn format_activation_error(
    engine: &LocalHostEngine,
    binding_id: &str,
    err: sage_acp_service::CodexSessionError,
) -> AppError {
    engine.emit(HostEvent::HarnessesUpdated);
    let err_dbg = format!("{err:?}");
    let looks_like_auth = err_dbg.to_ascii_lowercase().contains("auth")
        || err_dbg.to_ascii_lowercase().contains("sign")
        || err_dbg.to_ascii_lowercase().contains("login")
        || err_dbg.to_ascii_lowercase().contains("unauthorized");
    if let Some(sign_in) = engine
        .harness_definitions()
        .into_iter()
        .find(|h| h.binding_id.as_deref() == Some(binding_id))
        .and_then(|h| h.sign_in)
        && (looks_like_auth
            || sign_in
                .offered_methods
                .as_ref()
                .is_some_and(|m| !m.is_empty()))
    {
        let cmd = sign_in.command.trim();
        let hint = sign_in.hint.trim();
        let detail = match (cmd.is_empty(), hint.is_empty()) {
            (false, false) => format!("Sign-in required: run `{cmd}` ({hint})"),
            (false, true) => format!("Sign-in required: run `{cmd}`"),
            (true, false) => format!("Sign-in required: {hint}"),
            (true, true) => "Sign-in required in Settings, Harnesses.".to_owned(),
        };
        return AppError::InvalidRequest(detail);
    }
    tracing::warn!(binding_id, raw_error = %err_dbg, "activate session failed");
    AppError::InvalidRequest(err.user_message())
}

impl LocalHostEngine {
    pub(crate) fn load_page_after_recovery(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
    ) -> AppResult<AcpChatPage> {
        let load = || {
            self.inner
                .acp
                .load_chat_page(project_id.clone(), chat_id.clone(), None)
                .map_err(invalid_request)
        };
        let page = load()?;
        let recovered = page.sessions.as_slice().iter().any(|session| {
            Some(&session.id) == page.current_session_id.as_ref()
                && session.runtime_epoch.is_some_and(|runtime_epoch| {
                    self.inner.acp.recover_failed_session(&RuntimeOwner {
                        project_id: project_id.clone(),
                        chat_id: chat_id.clone(),
                        session_id: session.id.clone(),
                        runtime_epoch,
                    })
                })
        });
        if recovered { load() } else { Ok(page) }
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
            AppError::InvalidRequest(
                "The selected harness is unavailable. Check Settings, Harnesses and try again."
                    .into(),
            )
        })
    }
}
