//! On-demand Codex live model discovery before starting a Codex ACP session.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::ProjectGeneration;
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ConfigIntent, ModeSelection};
use sage_acp_service::{
    AdmittedBindingRecord, BindingProjectRoot, CodexDiscoveryWindow, GetCodexDiscoveryRequest,
    ProjectRoots,
};
use sage_core::error::{AppError, AppResult};

pub(super) fn format_activation_error(
    rt: &super::BackendRuntime,
    binding_id: &str,
    err: impl std::fmt::Debug,
) -> AppError {
    rt.emit(super::BackendEvent::HarnessesUpdated);
    if let Some(sign_in) = rt
        .harness_definitions()
        .into_iter()
        .find(|h| h.binding_id.as_deref() == Some(binding_id))
        .and_then(|h| h.sign_in)
        && sign_in
            .offered_methods
            .as_ref()
            .is_some_and(|m| !m.is_empty())
    {
        let cmd = sign_in.command.trim();
        let hint = sign_in.hint.trim();
        let detail = match (cmd.is_empty(), hint.is_empty()) {
            (false, false) => format!("Sign-in required — run `{cmd}` ({hint})"),
            (false, true) => format!("Sign-in required — run `{cmd}`"),
            (true, false) => format!("Sign-in required — {hint}"),
            (true, true) => "Sign-in required in Settings → Harnesses.".to_owned(),
        };
        return AppError::InvalidRequest(detail);
    }
    AppError::InvalidRequest(format!("activate session failed: {err:?}"))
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
    let mut overlay = inner.acp.live_session_config(owner).filter(|o| !o.removed);
    for _ in 0..80 {
        if overlay.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        overlay = inner.acp.live_session_config(owner).filter(|o| !o.removed);
    }
    let Some(overlay) = overlay else {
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
    roots: &(dyn ProjectRoots + Sync),
    admitted: &AdmittedBindingRecord<'_>,
    project_generation: ProjectGeneration,
    binding_id: &BindingId,
    project_root: &BindingProjectRoot,
    requested: Option<ModelId>,
) -> AppResult<(Option<ModelId>, bool)> {
    let acp = &inner.acp;
    let database = &inner.database;
    let project_id = roots.project_id();
    if !admitted.has_model_discovery().unwrap_or(false) {
        return Ok((requested, false));
    }
    if acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some()
    {
        return Ok((requested, false));
    }
    let deadline = CodexDiscoveryWindow::new()
        .map_err(|e| AppError::InvalidRequest(format!("model discovery window failed: {e:?}")))?;
    let owned_root = admitted
        .project_root(database, roots)
        .map_err(|e| AppError::InvalidRequest(format!("codex project root unavailable: {e:?}")))?;
    let BindingProjectRoot::Codex(codex_root) = owned_root else {
        return Ok((requested, false));
    };
    let request = GetCodexDiscoveryRequest {
        refresh: false,
        project_id: project_id.clone(),
        project_generation,
        binding_id: binding_id.clone(),
    };
    let manager = acp.codex_discovery_manager();
    let prepared = manager
        .prepare(request, codex_root, deadline)
        .map_err(|e| AppError::InvalidRequest(format!("model discovery prepare failed: {e:?}")))?;
    let on_timeout = manager.cancellation(&prepared);
    let task = tokio::task::spawn_blocking(move || manager.discover(prepared));
    match tokio::time::timeout_at(tokio::time::Instant::from_std(deadline.cleanup_end()), task)
        .await
    {
        Ok(Ok(Ok(_))) => {}
        Ok(Ok(Err(e))) => {
            return Err(AppError::InvalidRequest(format!(
                "model discovery failed: {e:?}"
            )));
        }
        Ok(Err(_)) => {
            return Err(AppError::InvalidRequest(
                "model discovery worker panicked".into(),
            ));
        }
        Err(_) => {
            on_timeout();
            return Err(AppError::InvalidRequest("model discovery timed out".into()));
        }
    }
    let resolved = if acp
        .launch_model(admitted, project_root, requested.as_ref())
        .is_some()
    {
        requested
    } else {
        None
    };
    Ok((resolved, true))
}
