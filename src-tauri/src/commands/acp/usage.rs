use serde::Deserialize;
use tauri::State;

use crate::state::AppState;
use sage_acp_protocol::{
    contract::{ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
    usage::UsageState,
};
use sage_acp_service::{ipc::AcpIpcError, service::usage::ProviderUsageSummaryDto};

use super::errors::internal_error;
use super::helpers::snapshot_for;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AcpUsageRequest {
    pub(super) project_id: SageProjectId,
    pub(super) project_generation: ProjectGeneration,
    pub(super) chat_id: SageChatId,
    pub(super) session_id: SageAgentSessionId,
    pub(super) runtime_epoch: RuntimeEpoch,
}

#[tauri::command]
pub(crate) async fn get_acp_usage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: AcpUsageRequest,
) -> Result<UsageState, AcpIpcError> {
    let Some(owner) = current_owner(&state, request).await? else {
        return Ok(UsageState::Offline);
    };
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<AppState>();
        let (usage_state, rpc_accepted) = state.acp.read_usage_with_rpc(owner.clone());
        if !rpc_accepted
            && !matches!(usage_state, UsageState::Unsupported | UsageState::Offline)
            && let Some(binding_id) = state.acp.session_binding_id(&owner)
            && let Some(harness_id) = state.harnesses.harness_id_for_binding(&binding_id)
            && let Some((probed_binding, snapshot)) = state.harnesses.probe_usage(&harness_id)
        {
            state.acp.record_probed_quota(&probed_binding, &snapshot);
            if let Some(updated) = state.acp.update_session_usage(&owner, snapshot) {
                return updated;
            }
        }
        usage_state
    })
    .await
    .map_err(|_| internal_error())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AcpProviderBudgetRequest {
    pub(super) provider_id: String,
    pub(super) daily_usd_cap: Option<f64>,
    pub(super) weekly_usd_cap: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AcpProviderUsageRequest {
    pub(super) refresh: Option<bool>,
}

#[tauri::command]
pub(crate) async fn get_acp_provider_usage(
    app: tauri::AppHandle,
    request: Option<AcpProviderUsageRequest>,
) -> Result<ProviderUsageSummaryDto, AcpIpcError> {
    let refresh = request.and_then(|req| req.refresh).unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<AppState>();
        if refresh {
            let live_bindings = state.acp.refresh_live_quotas();
            let cold_harnesses: Vec<String> = state
                .harnesses
                .available_harness_ids()
                .into_iter()
                .filter(|harness_id| {
                    state
                        .harnesses
                        .binding_id_for_harness(harness_id)
                        .is_some_and(|binding_id| !live_bindings.contains(&binding_id))
                })
                .collect();
            if !cold_harnesses.is_empty() {
                std::thread::scope(|scope| {
                    for harness_id in &cold_harnesses {
                        let state = &*state;
                        scope.spawn(move || {
                            if let Some((binding_id, snapshot)) =
                                state.harnesses.probe_usage(harness_id)
                            {
                                state.acp.record_probed_quota(&binding_id, &snapshot);
                            }
                        });
                    }
                });
            }
        }
        state.acp.provider_usage().map_err(|_| internal_error())
    })
    .await
    .map_err(|_| internal_error())?
}

#[tauri::command]
pub(crate) async fn set_acp_provider_spend_budget(
    app: tauri::AppHandle,
    request: AcpProviderBudgetRequest,
) -> Result<ProviderUsageSummaryDto, AcpIpcError> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        app.state::<AppState>()
            .acp
            .set_provider_spend_budget(
                request.provider_id,
                request.daily_usd_cap,
                request.weekly_usd_cap,
            )
            .map_err(|_| internal_error())
    })
    .await
    .map_err(|_| internal_error())?
}

pub(super) async fn current_owner(
    state: &AppState,
    request: AcpUsageRequest,
) -> Result<Option<RuntimeOwner>, AcpIpcError> {
    let (_transition, snapshot) = snapshot_for(
        state,
        request.project_id.clone(),
        request.project_generation,
        request.chat_id.clone(),
    )
    .await?;
    Ok((snapshot.session_id.as_ref() == Some(&request.session_id)
        && snapshot.runtime_epoch == Some(request.runtime_epoch))
    .then_some(RuntimeOwner {
        project_id: request.project_id,
        chat_id: request.chat_id,
        session_id: request.session_id,
        runtime_epoch: request.runtime_epoch,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::acp::goal::integration_tests::fixture;

    #[tokio::test]
    async fn only_the_current_runtime_is_read_and_one_without_usage_is_unsupported() {
        let (state, goal, calls) = fixture(Ok(()));
        let request = |session_id: &SageAgentSessionId, epoch| AcpUsageRequest {
            project_id: goal.project_id.clone(),
            project_generation: goal.project_generation,
            chat_id: goal.chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(epoch).unwrap(),
        };
        let foreign = SageAgentSessionId::parse("foreign-session").unwrap();
        for stale in [request(&goal.session_id, 2), request(&foreign, 1)] {
            assert_eq!(current_owner(&state, stale).await.unwrap(), None);
        }
        let owner = current_owner(&state, request(&goal.session_id, 1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.acp.read_usage(owner.clone()), UsageState::Unsupported);
        let retired = RuntimeOwner {
            runtime_epoch: RuntimeEpoch::new(2).unwrap(),
            ..owner
        };
        assert_eq!(state.acp.read_usage(retired), UsageState::Offline);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        let budget_updated = state
            .acp
            .set_provider_spend_budget("anthropic".into(), Some(10.0), Some(40.0))
            .expect("budget update");
        assert!(budget_updated.quotas.is_empty());
        let summary = state.acp.provider_usage().expect("provider usage");
        assert!(summary.updated_at_ms >= 0);

        state.acp.shutdown_blocking().unwrap();
    }
}
