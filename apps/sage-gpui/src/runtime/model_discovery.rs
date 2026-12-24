//! On-demand Codex live model discovery before starting a Codex ACP session.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::ProjectGeneration;
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{
    ConfigId, ConfigIntent, ConfigKind, ConfigMutation, ConfigValue, ModeSelection, SessionConfig,
    SessionConfigOverlay,
};
use sage_acp_service::{
    AdmittedBindingRecord, BindingProjectRoot, CodexDiscoveryWindow, CodexRunError,
    GetCodexDiscoveryRequest, ProjectRoots,
};
use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

pub(super) struct DirectProjectRoots {
    pub(super) project_id: sage_acp_protocol::contract::SageProjectId,
    pub(super) generation: ProjectGeneration,
}

impl ProjectRoots for DirectProjectRoots {
    fn project_id(&self) -> &sage_acp_protocol::contract::SageProjectId {
        &self.project_id
    }

    fn root_authority(
        &self,
        database: &Database,
        root_id: &sage_acp_protocol::contract::SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        database.project_root_authority_for(&self.project_id, self.generation, root_id)
    }
}

pub type SaveFirst = Box<dyn FnOnce() + Send>;

pub struct SendPromptRequest {
    pub project_id: String,
    pub chat_id: String,
    pub binding_id: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub access_mode: SessionAccessMode,
    pub prompt_text: String,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
}

pub struct SteerTurnRequest {
    pub project_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub binding_id: String,
    pub queue_id: u64,
    pub prompt_text: String,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    pub plans_under: Option<SessionAccessMode>,
}

pub(super) fn resolve_launch_effort_choice(
    inner: &super::RuntimeInner,
    admitted: &AdmittedBindingRecord<'_>,
    project_root: &BindingProjectRoot,
    parsed_model: Option<&ModelId>,
    effort: Option<&str>,
) -> AppResult<Option<sage_acp_service::LaunchEffortChoice>> {
    let Some(effort) = effort.map(str::trim).filter(|e| !e.is_empty()) else {
        return Ok(None);
    };
    let mut model = inner.acp.launch_model(admitted, project_root, parsed_model);
    if model.is_none() {
        let _ = if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| admitted.launch_models(true))
        } else {
            admitted.launch_models(true)
        };
        model = inner.acp.launch_model(admitted, project_root, parsed_model);
    }
    let Some(model) = model else {
        tracing::warn!(
            binding_id = admitted.binding_id(),
            effort,
            "model metadata unavailable on cold start; proceeding with default session effort"
        );
        return Ok(None);
    };
    if model.effort_levels.is_none() {
        return Ok(None);
    }
    let choice = admitted
        .launch_effort_choice(&model, effort)
        .ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "Model '{}' does not offer thinking effort '{effort}'.",
                model.name
            ))
        })?;
    Ok(Some(choice))
}

pub(super) fn format_activation_error(
    rt: &super::BackendRuntime,
    binding_id: &str,
    err: sage_acp_service::CodexSessionError,
) -> AppError {
    rt.emit(super::BackendEvent::HarnessesUpdated);
    let err_dbg = format!("{err:?}");
    let looks_like_auth = err_dbg.to_ascii_lowercase().contains("auth")
        || err_dbg.to_ascii_lowercase().contains("sign")
        || err_dbg.to_ascii_lowercase().contains("login")
        || err_dbg.to_ascii_lowercase().contains("unauthorized");
    if let Some(sign_in) = rt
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
    // P2-6: surface the specific redacted session-activation reason instead of a single generic string.
    AppError::InvalidRequest(err.user_message())
}

async fn wait_live_session_config(
    inner: &super::RuntimeInner,
    owner: &RuntimeOwner,
) -> Option<SessionConfigOverlay> {
    let mut overlay = inner.acp.live_session_config(owner).filter(|o| !o.removed);
    for _ in 0..80 {
        if overlay.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        overlay = inner.acp.live_session_config(owner).filter(|o| !o.removed);
    }
    overlay
}

pub(super) async fn apply_session_access_mode(
    inner: &super::RuntimeInner,
    owner: &RuntimeOwner,
    binding_id: &str,
    access_mode: SessionAccessMode,
) -> AppResult<()> {
    let Some(native) = sage_acp_core::session_mode(binding_id, access_mode) else {
        return Ok(());
    };
    let Some(overlay) = wait_live_session_config(inner, owner).await else {
        return Err(AppError::InvalidRequest(
            "Timed out waiting for harness session configuration.".into(),
        ));
    };
    match overlay.config.select_mode(native) {
        ModeSelection::Current => Ok(()),
        ModeSelection::NotOffered => Err(AppError::InvalidRequest(format!(
            "This harness session does not offer '{native}'; choose another access mode."
        ))),
        ModeSelection::Change { mutation, .. } => {
            inner
                .acp
                .configure_session(ConfigIntent {
                    owner: owner.clone(),
                    expected_config_revision: overlay.config_revision,
                    mutation,
                })
                .map_err(|e| AppError::InvalidRequest(format!("set access mode failed: {e:?}")))?;
            for _ in 0..80 {
                let ready = inner
                    .acp
                    .live_session_config(owner)
                    .is_some_and(|o| !o.removed && o.config.in_mode(native));
                if ready {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            Err(AppError::InvalidRequest(format!(
                "Timed out switching harness session to '{native}'."
            )))
        }
    }
}

pub(super) async fn resolve_launch_model_for_session(
    inner: &super::RuntimeInner,
    roots: &DirectProjectRoots,
    admitted: &AdmittedBindingRecord<'_>,
    binding_id: &BindingId,
    project_root: &BindingProjectRoot,
    requested: Option<ModelId>,
    effort_requested: bool,
) -> AppResult<(Option<ModelId>, bool)> {
    let acp = &inner.acp;
    let database = &inner.database;
    let project_id = &roots.project_id;
    let project_generation = roots.generation;
    if !admitted.has_model_discovery().unwrap_or(false) {
        let cold_models = admitted
            .launch_models(false)
            .is_none_or(|models| models.is_empty());
        if (requested.is_some() || effort_requested) && cold_models {
            let probed = tokio::task::block_in_place(|| admitted.launch_models(true));
            let resolved = match (&requested, probed.as_deref()) {
                (Some(req), Some(models)) if !models.is_empty() => {
                    sage_domain::harness::ModelOption::launched(models, Some(req.as_str()))
                        .and(requested)
                }
                (Some(_), _) => requested,
                (None, _) => None,
            };
            let refreshed = probed.as_ref().is_some_and(|m| !m.is_empty());
            return Ok((resolved, refreshed));
        }
        return Ok((requested, false));
    }
    if acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some()
    {
        return Ok((requested, false));
    }
    let deadline = CodexDiscoveryWindow::new().map_err(model_discovery_failed)?;
    let request = GetCodexDiscoveryRequest {
        refresh: true,
        project_id: project_id.clone(),
        project_generation,
        binding_id: binding_id.clone(),
    };
    let manager = acp.codex_discovery_manager();
    loop {
        let owned_root = admitted.project_root(database, roots).map_err(|e| {
            AppError::InvalidRequest(format!("codex project root unavailable: {e:?}"))
        })?;
        let BindingProjectRoot::Codex(codex_root) = owned_root else {
            return Ok((requested, false));
        };
        let prepared = match manager.prepare(request.clone(), codex_root, deadline) {
            Err(CodexRunError::Busy) => {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                continue;
            }
            Err(CodexRunError::Timeout) => {
                return Err(AppError::InvalidRequest(
                    "Codex is still busy starting another chat. Try again in a moment.".into(),
                ));
            }
            prepared => prepared.map_err(model_discovery_failed)?,
        };
        let joined = prepared.joins_another();
        let _cancelled_with_the_message = manager.cancel_on_drop(&prepared);
        let discovering = std::sync::Arc::clone(&manager);
        let task = tokio::task::spawn_blocking(move || discovering.discover(prepared));
        let cleanup_end = tokio::time::Instant::from_std(deadline.cleanup_end());
        match tokio::time::timeout_at(cleanup_end, task).await {
            Ok(Ok(Ok(_))) => break,
            Ok(Ok(Err(error))) if joined => {
                tracing::debug!(
                    ?error,
                    "the Codex start this message waited for ended early"
                );
            }
            Ok(Ok(Err(error))) => return Err(model_discovery_failed(error)),
            Ok(Err(error)) => return Err(model_discovery_failed(error)),
            Err(error) => return Err(model_discovery_failed(error)),
        }
    }
    let offered = acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some();
    Ok((requested.filter(|_| offered), true))
}

fn model_discovery_failed(error: impl std::fmt::Debug) -> AppError {
    tracing::warn!(raw_error = ?error, "Codex model discovery failed");
    AppError::InvalidRequest(
        "Codex stopped or did not answer while starting. Try again, or check Settings, Harnesses."
            .into(),
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum EffortSelection {
    Current,
    PendingUnreported,
    NoLevels,
    NotOffered,
    Change(ConfigMutation),
}

fn is_effort_key(key: &str) -> bool {
    matches!(key, "effort" | "thought_level")
}

/// Evaluates whether `config` already matches `effort` (or the session default when `None`),
/// is still waiting on an unreported effort option (e.g. resumed Codex session), does not
/// offer it, or needs a `ConfigMutation`.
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

/// Applies the requested thinking effort (or resets to default when `None`) on an active session.
/// Returns whether it applies: a session that reports no effort levels keeps its own default.
pub(super) async fn apply_session_effort(
    inner: &super::RuntimeInner,
    owner: &RuntimeOwner,
    effort: Option<&str>,
) -> AppResult<bool> {
    let explicit = effort.map(str::trim).filter(|e| !e.is_empty());
    let mut overlay = None;
    for _ in 0..80 {
        let cur = inner.acp.live_session_config(owner).filter(|o| !o.removed);
        if let Some(o) = cur
            && select_effort_option(&o.config, explicit) != EffortSelection::PendingUnreported
        {
            overlay = Some(o);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let Some(overlay) = overlay else {
        return Ok(explicit.is_none());
    };
    let label = explicit.unwrap_or("default");
    let mutation = match select_effort_option(&overlay.config, explicit) {
        EffortSelection::Current => return Ok(true),
        EffortSelection::PendingUnreported | EffortSelection::NoLevels => return Ok(false),
        EffortSelection::NotOffered => {
            return Err(AppError::InvalidRequest(format!(
                "This session does not offer thinking effort '{label}'."
            )));
        }
        EffortSelection::Change(mutation) => mutation,
    };
    inner
        .acp
        .configure_session(ConfigIntent {
            owner: owner.clone(),
            expected_config_revision: overlay.config_revision,
            mutation,
        })
        .map_err(|e| AppError::InvalidRequest(format!("set thinking effort failed: {e:?}")))?;
    for _ in 0..80 {
        let ready = inner.acp.live_session_config(owner).is_some_and(|o| {
            !o.removed && select_effort_option(&o.config, explicit) == EffortSelection::Current
        });
        if ready {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    Err(AppError::InvalidRequest(format!(
        "Timed out switching thinking effort to '{label}'."
    )))
}
