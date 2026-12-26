//! Live session configuration application (mode, model, thinking effort) and launch discovery.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ConfigIntent, ModeSelection, SessionConfigOverlay};
use sage_acp_service::{
    AdmittedBindingRecord, BindingProjectRoot, CodexDiscoveryWindow, CodexRunError,
    GetCodexDiscoveryRequest,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;

use crate::acp_session::{
    DirectProjectRoots, EffortSelection, ModelSelection, select_effort_option, select_model_option,
};
use crate::local_engine::EngineInner;

const MODEL_OPTIONS_POLLS: usize = 1_200;

async fn wait_live_session_config(
    inner: &EngineInner,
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

pub(crate) async fn apply_session_access_mode(
    inner: &EngineInner,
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

pub(crate) async fn apply_session_model(
    inner: &EngineInner,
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

pub(crate) async fn apply_session_effort(
    inner: &EngineInner,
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

pub(crate) async fn resolve_launch_model_for_session(
    inner: &EngineInner,
    roots: &DirectProjectRoots,
    admitted: &AdmittedBindingRecord<'_>,
    binding_id: &BindingId,
    project_root: &BindingProjectRoot,
    requested: Option<ModelId>,
    effort_requested: bool,
) -> AppResult<(Option<ModelId>, bool)> {
    if !admitted.has_model_discovery().unwrap_or(false) {
        let cold_models = admitted
            .launch_models(false)
            .is_none_or(|models| models.is_empty());
        if (requested.is_some() || effort_requested) && cold_models {
            let probed = tokio::task::block_in_place(|| admitted.launch_models(true));
            let resolved = match (&requested, probed.as_deref()) {
                (Some(req), Some(models)) if !models.is_empty() => {
                    ModelOption::launched(models, Some(req.as_str())).and(requested)
                }
                (Some(_), _) => requested,
                (None, _) => None,
            };
            let refreshed = probed.as_ref().is_some_and(|m| !m.is_empty());
            return Ok((resolved, refreshed));
        }
        return Ok((requested, false));
    }
    if inner
        .acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some()
    {
        return Ok((requested, false));
    }
    let deadline = CodexDiscoveryWindow::new().map_err(model_discovery_failed)?;
    let request = GetCodexDiscoveryRequest {
        refresh: true,
        project_id: roots.project_id.clone(),
        project_generation: roots.generation,
        binding_id: binding_id.clone(),
    };
    let manager = inner.acp.codex_discovery_manager();
    loop {
        let owned_root = admitted.project_root(&inner.database, roots).map_err(|e| {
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
            Ok(Ok(Err(_))) if joined => {}
            Ok(Ok(Err(error))) => return Err(model_discovery_failed(error)),
            Ok(Err(error)) => return Err(model_discovery_failed(error)),
            Err(error) => return Err(model_discovery_failed(error)),
        }
    }
    let offered = inner
        .acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some();
    Ok((requested.filter(|_| offered), true))
}

pub(crate) fn resolve_launch_effort_choice(
    inner: &EngineInner,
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

fn model_discovery_failed(error: impl std::fmt::Debug) -> AppError {
    tracing::warn!(raw_error = ?error, "Codex model discovery failed");
    AppError::InvalidRequest(
        "Codex stopped or did not answer while starting. Try again, or check Settings, Harnesses."
            .into(),
    )
}
