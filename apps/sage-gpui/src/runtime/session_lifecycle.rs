//! Session reuse planning, cold-to-warm epoch selection, and live model switching.

use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::{Residency, SessionState};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{
    ConfigId, ConfigIntent, ConfigKind, ConfigMutation, ConfigValue, SessionConfig,
};
use sage_acp_store::{AcpChatPage, ActivateSessionCommand, SessionProjection};
use sage_core::error::{AppError, AppResult};

use super::model_discovery::DirectProjectRoots;

const MODEL_OPTIONS_POLLS: usize = 1_200;

pub(super) enum ColdActivateError {
    Setup(AppError),
    Session(sage_acp_service::CodexSessionError),
}

pub(super) struct ColdActivateRequest<'a> {
    pub binding: &'a BindingId,
    pub admitted: Option<sage_acp_service::AdmittedBindingRecord<'a>>,
    pub project_id: &'a SageProjectId,
    pub chat_id: &'a SageChatId,
    pub projection_revision: ProjectionRevision,
    pub session_id: &'a SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub want_full_access: bool,
}

/// How `send_prompt_inner` should obtain an active runtime for a chat turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionReusePlan {
    /// Chat has no head session yet; call `start_session` then `activate_session`.
    StartNew,
    /// Head session belongs to a different binding or reached a terminal state; replace it.
    SwitchHead,
    /// Head session is already hot on the matching binding; reuse `RuntimeOwner` directly.
    ReuseHot {
        session_id: SageAgentSessionId,
        runtime_epoch: RuntimeEpoch,
        existing_model_id: Option<String>,
    },
    /// Head session is cold (`Created` or `Ready`) on the matching binding; activate with its next epoch.
    ActivateCold {
        session_id: SageAgentSessionId,
        runtime_epoch: RuntimeEpoch,
        existing_model_id: Option<String>,
    },
    /// Head session is mid-transition (`Starting`, `Recovering`, `Closing`) or lacks a valid epoch.
    Busy,
}

/// Canonical binding equality via `sage_acp_service::canonical_access_binding_key`
/// (maps the retired `claude-agent-acp` alias to `claude-code-sdk`).
pub fn same_binding(a: &str, b: &str) -> bool {
    sage_acp_service::canonical_access_binding_key(a)
        == sage_acp_service::canonical_access_binding_key(b)
}

/// Plans whether to start, replace, reuse hot, or re-activate cold for a chat's head session.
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

pub(super) fn plan_page_session_reuse(page: &AcpChatPage, binding_id: &str) -> SessionReusePlan {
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

fn is_model_key(key: &str) -> bool {
    key == "model"
}

/// Evaluates whether `config` already matches `requested_model` or needs a `ConfigMutation`.
pub fn select_model_option(
    config: &SessionConfig,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> ModelSelection {
    let Some(target) = requested_model.map(str::trim).filter(|m| !m.is_empty()) else {
        return ModelSelection::Current;
    };
    let Some(option) = config.config_options.as_slice().iter().find(|opt| {
        opt.category
            .as_ref()
            .is_some_and(|c| is_model_key(c.as_str()))
            || is_model_key(opt.id.as_str())
    }) else {
        if config
            .unreported
            .as_slice()
            .iter()
            .any(|id| is_model_key(id.as_str()))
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

/// Applies the requested model to an existing active session before effort configuration.
pub(super) async fn apply_session_model(
    inner: &super::RuntimeInner,
    owner: &RuntimeOwner,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> AppResult<()> {
    let Some(target) = requested_model.map(str::trim).filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    if existing_model_id == Some(target)
        && inner.acp.live_session_config(owner).is_none_or(|o| {
            o.removed
                || select_model_option(&o.config, Some(target), existing_model_id)
                    == ModelSelection::Current
        })
    {
        return Ok(());
    }
    let mut overlay = None;
    for _ in 0..MODEL_OPTIONS_POLLS {
        let cur = inner.acp.live_session_config(owner).filter(|o| !o.removed);
        if let Some(o) = cur
            && select_model_option(&o.config, Some(target), existing_model_id)
                != ModelSelection::PendingUnreported
        {
            overlay = Some(o);
            break;
        }
        if !inner.acp.session_is_live(owner) {
            return Err(AppError::InvalidRequest(
                "The agent stopped while it was starting. Try sending again.".into(),
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let Some(overlay) = overlay else {
        return Err(AppError::InvalidRequest(
            "Timed out waiting for harness model options.".into(),
        ));
    };
    let mutation = match select_model_option(&overlay.config, Some(target), existing_model_id) {
        ModelSelection::Current => return Ok(()),
        ModelSelection::PendingUnreported => {
            return Err(AppError::InvalidRequest(
                "Timed out waiting for harness model options.".into(),
            ));
        }
        ModelSelection::NotOffered => {
            return Err(AppError::InvalidRequest(format!(
                "This session does not offer model '{target}'."
            )));
        }
        ModelSelection::Change(mutation) => mutation,
    };
    inner
        .acp
        .configure_session(ConfigIntent {
            owner: owner.clone(),
            expected_config_revision: overlay.config_revision,
            mutation,
        })
        .map_err(|e| AppError::InvalidRequest(format!("set model failed: {e:?}")))?;
    for _ in 0..80 {
        let ready = inner.acp.live_session_config(owner).is_some_and(|o| {
            !o.removed
                && select_model_option(&o.config, Some(target), existing_model_id)
                    == ModelSelection::Current
        });
        if ready {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    Err(AppError::InvalidRequest(format!(
        "Timed out switching session model to '{target}'."
    )))
}

impl super::BackendRuntime {
    pub fn models_for_harness(&self, harness_id: &str) -> Vec<sage_domain::harness::ModelOption> {
        self.inner.harnesses.models(harness_id).unwrap_or_default()
    }

    /// Non-probing cached/known model lookup safe on the UI thread (0ms stall).
    pub fn known_models_for_harness(
        &self,
        harness_id: &str,
    ) -> Vec<sage_domain::harness::ModelOption> {
        self.inner
            .harnesses
            .known_models(harness_id)
            .unwrap_or_default()
    }

    pub(super) fn load_page_after_recovery(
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

    pub(super) async fn resolve_binding_or_heal(
        &self,
        binding: &BindingId,
    ) -> AppResult<sage_acp_service::AdmittedBindingRecord<'_>> {
        if let Ok(record) = self.inner.acp.resolve_session_binding(binding) {
            return Ok(record);
        }
        let rt = self.clone();
        let _ = tokio::task::spawn_blocking(move || rt.rediscover_harnesses_blocking()).await;
        self.inner.acp.resolve_session_binding(binding).map_err(|e| {
            tracing::warn!(binding_id = binding.as_str(), raw_error = ?e, "binding unavailable");
            AppError::InvalidRequest(
                "The selected harness is unavailable. Check Settings -> Harnesses and try again."
                    .into(),
            )
        })
    }

    /// Single shared cold-session activation path used by prompt send, cold fork parent wake,
    /// and lazy unstarted-fork rebind (`P2-1`, `P2-3`, `P3-2`).
    pub(super) async fn activate_cold_session<'a>(
        &'a self,
        req: ColdActivateRequest<'a>,
    ) -> Result<RuntimeOwner, ColdActivateError> {
        let admitted = match req.admitted {
            Some(record) => record,
            None => self
                .resolve_binding_or_heal(req.binding)
                .await
                .map_err(ColdActivateError::Setup)?,
        };
        let generation =
            ProjectGeneration::new(1).map_err(|e| ColdActivateError::Setup(invalid_request(e)))?;
        let roots = DirectProjectRoots {
            project_id: req.project_id.clone(),
            generation,
        };
        let project_root = admitted
            .project_root(&self.inner.database, &roots)
            .map_err(|e| {
                tracing::warn!(raw_error = ?e, "project root admission failed");
                ColdActivateError::Setup(AppError::InvalidRequest(
                    "Project folder is unavailable. Reopen the project and try again.".into(),
                ))
            })?;
        let cmd = ActivateSessionCommand {
            project_id: req.project_id.clone(),
            chat_id: req.chat_id.clone(),
            expected_projection_revision: req.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: req.session_id.clone(),
            runtime_epoch: req.runtime_epoch,
            artifact_digest: admitted.identity().binding_digest_hex.to_owned(),
            now_millis: sage_core::time::now_millis(),
        };
        self.inner
            .acp
            .activate_session_with_full_access(
                admitted,
                cmd,
                project_root,
                Some(req.want_full_access),
            )
            .await
            .map_err(ColdActivateError::Session)
    }

    pub fn set_chat_page_load_delay(&self, delay: Option<std::time::Duration>) {
        let ms = delay
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        self.inner
            .chat_page_load_delay_ms
            .store(ms, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn chat_page_load_delay(&self) -> Option<std::time::Duration> {
        let ms = self
            .inner
            .chat_page_load_delay_ms
            .load(std::sync::atomic::Ordering::Relaxed);
        (ms > 0).then(|| std::time::Duration::from_millis(ms))
    }
}

pub(super) fn invalid_request(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

pub(super) fn session_control_err(err: sage_acp_core::SessionControlError) -> AppError {
    use sage_acp_core::SessionControlError;
    match err {
        SessionControlError::Refused(Some(msg))
        | SessionControlError::RecoveryRequired(Some(msg)) => {
            AppError::InvalidRequest(msg.as_str().to_owned())
        }
        SessionControlError::Refused(None) => {
            AppError::InvalidRequest("The harness declined to rewind this turn.".into())
        }
        SessionControlError::Unavailable => AppError::InvalidRequest(
            "Rewind is not available for this turn in the current session state.".into(),
        ),
        SessionControlError::RecoveryRequired(None) => AppError::InvalidRequest(
            "Rewind could not be confirmed; reload the chat and try again.".into(),
        ),
        SessionControlError::Late => AppError::InvalidRequest(
            "This turn changed before rewind ran; reload and try again.".into(),
        ),
    }
}
