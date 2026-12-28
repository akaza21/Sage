//! Live session configuration application (mode, model, thinking effort) and launch discovery.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ModeSelection, SessionConfig};
use sage_acp_service::{
    AdmittedBindingRecord, BindingProjectRoot, CodexDiscoveryWindow, CodexRunError,
    GetCodexDiscoveryRequest,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;

use crate::acp_session::{
    DEFAULT_MODEL_UNKNOWN, DirectProjectRoots, EffortSelection, ModelSelection, invalid_request,
    select_effort_option, select_model_option,
};
use crate::live_config::{SETTING_POLLS, poll, wanted};
use crate::local_engine::EngineInner;

const MODEL_OPTIONS_POLLS: usize = 1_200;

pub(crate) async fn apply_session_access_mode(
    inner: &EngineInner,
    owner: &RuntimeOwner,
    binding_id: &str,
    access_mode: SessionAccessMode,
) -> AppResult<()> {
    let Some(native) = sage_acp_core::session_mode(binding_id, access_mode) else {
        return Ok(());
    };
    let Some(overlay) = poll(SETTING_POLLS, || inner.live_config(owner)).await else {
        return Err(invalid_request(
            "Timed out waiting for harness session configuration.",
        ));
    };
    match overlay.config.select_mode(native) {
        ModeSelection::Current => Ok(()),
        ModeSelection::NotOffered => Err(AppError::InvalidRequest(format!(
            "This harness session does not offer '{native}'; choose another access mode."
        ))),
        ModeSelection::Change { mutation, .. } => {
            let timed_out = format!("Timed out switching harness session to '{native}'.");
            let labels = ("access mode", timed_out);
            let in_mode = |config: &SessionConfig| config.in_mode(native);
            inner
                .change_setting(owner, &overlay, mutation, labels, in_mode)
                .await
        }
    }
}

pub(crate) async fn apply_session_model(
    inner: &EngineInner,
    owner: &RuntimeOwner,
    requested_model: Option<&str>,
    existing_model_id: Option<&str>,
) -> AppResult<bool> {
    let Some(target) = wanted(requested_model) else {
        return Ok(true);
    };
    let select =
        |config: &SessionConfig| select_model_option(config, Some(target), existing_model_id);
    let in_use = |config: &SessionConfig| select(config) == ModelSelection::Current;
    if existing_model_id == Some(target)
        && inner
            .live_config(owner)
            .is_none_or(|live| in_use(&live.config))
    {
        return Ok(true);
    }
    let reported = || {
        let live = inner
            .live_config(owner)
            .filter(|live| select(&live.config) != ModelSelection::PendingUnreported);
        live.map(Some)
            .or_else(|| (!inner.acp.session_is_live(owner)).then_some(None))
    };
    let keeps_own_model = target == ModelOption::AGENTS_OWN && existing_model_id.is_none();
    let polls = if keeps_own_model {
        SETTING_POLLS
    } else {
        MODEL_OPTIONS_POLLS
    };
    let Some(overlay) = poll(polls, reported).await else {
        if keeps_own_model && inner.live_config(owner).is_none() {
            return Ok(true);
        }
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
        ModelSelection::Current => return Ok(true),
        ModelSelection::PendingUnreported => {
            return Err(invalid_request(
                "Timed out waiting for harness model options.",
            ));
        }
        ModelSelection::NotOffered => return Ok(false),
        ModelSelection::DefaultUnknown => {
            return Err(invalid_request(DEFAULT_MODEL_UNKNOWN));
        }
        ModelSelection::Change(mutation) => mutation,
    };
    let timed_out = format!("Timed out switching session model to '{target}'.");
    inner
        .change_setting(owner, &overlay, mutation, ("model", timed_out), in_use)
        .await?;
    Ok(true)
}

pub(crate) async fn apply_session_effort(
    inner: &EngineInner,
    owner: &RuntimeOwner,
    effort: Option<&str>,
) -> AppResult<bool> {
    let explicit = wanted(effort);
    let reported = || {
        inner.live_config(owner).filter(|live| {
            select_effort_option(&live.config, explicit) != EffortSelection::PendingUnreported
        })
    };
    let Some(overlay) = poll(SETTING_POLLS, reported).await else {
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
    let timed_out = format!("Timed out switching thinking effort to '{label}'.");
    let labels = ("thinking effort", timed_out);
    let applied =
        |config: &SessionConfig| select_effort_option(config, explicit) == EffortSelection::Current;
    inner
        .change_setting(owner, &overlay, mutation, labels, applied)
        .await?;
    Ok(true)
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
                return Err(invalid_request(
                    "Codex is still busy starting another chat. Try again in a moment.",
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
    let Some(effort) = wanted(effort) else {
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

fn model_discovery_failed(error: impl std::fmt::Debug) -> AppError {
    tracing::warn!(raw_error = ?error, "Codex model discovery failed");
    invalid_request(
        "Codex stopped or did not answer while starting. Try again, or check Settings, Harnesses.",
    )
}
