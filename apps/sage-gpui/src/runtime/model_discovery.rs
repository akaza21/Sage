//! On-demand Codex live model discovery before starting a Codex ACP session.

use sage_acp_protocol::contract::ProjectGeneration;
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_service::{
    AdmittedBindingRecord, BindingProjectRoot, CodexDiscoveryWindow, GetCodexDiscoveryRequest,
    ProjectRoots,
};
use sage_core::error::{AppError, AppResult};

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
