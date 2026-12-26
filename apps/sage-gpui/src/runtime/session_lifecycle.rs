//! Session reuse planning, cold-to-warm epoch selection, and live model switching.

use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::lifecycle::{Residency, SessionState};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ConfigMutation, SessionConfig};
use sage_acp_store::{AcpChatPage, ActivateSessionCommand, SessionProjection};
use sage_core::error::{AppError, AppResult};

use super::invalid_request;
use super::live_config::{Choice, Offer, choose, offer, poll, wanted_model};
use super::model_discovery::{DirectProjectRoots, format_activation_error};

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

impl From<AppError> for ColdActivateError {
    fn from(error: AppError) -> Self {
        Self::Setup(error)
    }
}

impl ColdActivateError {
    pub(super) fn report(self, rt: &super::BackendRuntime, binding: &BindingId) -> AppError {
        match self {
            Self::Setup(error) => error,
            Self::Session(error) => format_activation_error(rt, binding.as_str(), error),
        }
    }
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
    plan_session_reuse(page.current_session(), binding_id)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ModelSelection {
    Current,
    PendingUnreported,
    NotOffered,
    Change(ConfigMutation),
}

/// Evaluates whether `config` already matches `requested_model` or needs a `ConfigMutation`.
pub fn select_model_option(
    config: &SessionConfig,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> ModelSelection {
    let Some(target) = wanted_model(requested_model) else {
        return ModelSelection::Current;
    };
    let option = match offer(config, |key| key == "model") {
        Offer::Option(option) => option,
        Offer::Unreported => return ModelSelection::PendingUnreported,
        Offer::Missing if existing_model_id == Some(target) => return ModelSelection::Current,
        Offer::Missing => return ModelSelection::NotOffered,
    };
    match choose(config, option, target) {
        Choice::Current => ModelSelection::Current,
        Choice::NotOffered => ModelSelection::NotOffered,
        Choice::Change(mutation) => ModelSelection::Change(mutation),
    }
}

/// Applies the requested model to an existing active session before effort configuration.
pub(super) async fn apply_session_model(
    inner: &super::RuntimeInner,
    owner: &RuntimeOwner,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> AppResult<()> {
    let Some(target) = wanted_model(requested_model) else {
        return Ok(());
    };
    let select =
        |config: &SessionConfig| select_model_option(config, Some(target), existing_model_id);
    let in_use = |config: &SessionConfig| select(config) == ModelSelection::Current;
    if existing_model_id == Some(target)
        && inner
            .live_config(owner)
            .is_none_or(|live| in_use(&live.config))
    {
        return Ok(());
    }
    let reported = || {
        let live = inner
            .live_config(owner)
            .filter(|live| select(&live.config) != ModelSelection::PendingUnreported);
        live.map(Some)
            .or_else(|| (!inner.acp.session_is_live(owner)).then_some(None))
    };
    let Some(overlay) = poll(MODEL_OPTIONS_POLLS, reported).await else {
        return Err(invalid_request(
            "Timed out waiting for harness model options.",
        ));
    };
    let Some(overlay) = overlay else {
        return Err(invalid_request(
            "The agent stopped while it was starting. Try sending again.",
        ));
    };
    let mutation = match select(&overlay.config) {
        ModelSelection::Current => return Ok(()),
        ModelSelection::PendingUnreported => {
            return Err(invalid_request(
                "Timed out waiting for harness model options.",
            ));
        }
        ModelSelection::NotOffered => {
            return Err(AppError::InvalidRequest(format!(
                "This session does not offer model '{target}'."
            )));
        }
        ModelSelection::Change(mutation) => mutation,
    };
    let timed_out = format!("Timed out switching session model to '{target}'.");
    inner
        .change_setting(owner, &overlay, mutation, ("model", timed_out), in_use)
        .await
}

impl super::BackendRuntime {
    pub(super) fn harness_of(
        &self,
        binding_id: &str,
    ) -> Option<sage_domain::harness::HarnessDefinition> {
        self.harness_definitions()
            .into_iter()
            .find(|harness| harness.binding_id.as_deref() == Some(binding_id))
    }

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
        let load = || self.fresh_page(project_id, chat_id);
        let page = load()?;
        let recovered = page
            .current_owner()
            .is_some_and(|owner| self.inner.acp.recover_failed_session(&owner));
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
            invalid_request("The selected harness is unavailable. Check Settings, Harnesses and try again.")
        })
    }

    pub(super) fn admit_project_root(
        &self,
        admitted: &sage_acp_service::AdmittedBindingRecord<'_>,
        project_id: &SageProjectId,
    ) -> AppResult<(DirectProjectRoots, sage_acp_service::BindingProjectRoot)> {
        let roots = DirectProjectRoots {
            project_id: project_id.clone(),
            generation: ProjectGeneration::new(1).map_err(invalid_request)?,
        };
        let root = admitted.project_root(&self.inner.database, &roots);
        let root = root.map_err(|e| {
            tracing::warn!(raw_error = ?e, "project root admission failed");
            invalid_request("Project folder is unavailable. Reopen the project and try again.")
        })?;
        Ok((roots, root))
    }

    /// Single shared cold-session activation path used by prompt send, cold fork parent wake,
    /// and lazy unstarted-fork rebind (`P2-1`, `P2-3`, `P3-2`).
    pub(super) async fn activate_cold_session<'a>(
        &'a self,
        req: ColdActivateRequest<'a>,
    ) -> Result<RuntimeOwner, ColdActivateError> {
        let admitted = match req.admitted {
            Some(record) => record,
            None => self.resolve_binding_or_heal(req.binding).await?,
        };
        let (_, project_root) = self.admit_project_root(&admitted, req.project_id)?;
        let cmd = ActivateSessionCommand {
            owner: RuntimeOwner {
                project_id: req.project_id.clone(),
                chat_id: req.chat_id.clone(),
                session_id: req.session_id.clone(),
                runtime_epoch: req.runtime_epoch,
            },
            expected_projection_revision: req.projection_revision,
            client_intent_id: ClientIntentId::new(),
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

pub(super) fn session_control_err(err: sage_acp_core::SessionControlError) -> AppError {
    use sage_acp_core::SessionControlError;
    match err {
        SessionControlError::Refused(Some(msg))
        | SessionControlError::RecoveryRequired(Some(msg)) => {
            AppError::InvalidRequest(msg.as_str().to_owned())
        }
        SessionControlError::Refused(None) => {
            invalid_request("The harness declined to rewind this turn.")
        }
        SessionControlError::Unavailable => {
            invalid_request("Rewind is not available for this turn in the current session state.")
        }
        SessionControlError::RecoveryRequired(None) => {
            invalid_request("Rewind could not be confirmed; reload the chat and try again.")
        }
        SessionControlError::Late => {
            invalid_request("This turn changed before rewind ran; reload and try again.")
        }
    }
}
