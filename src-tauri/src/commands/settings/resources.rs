use sage_resource_monitor::{ResourceHistoryResponse, ResourceMonitor, ResourceSnapshot};
use std::sync::Arc;
use tauri::State;

async fn blocking<T: Send + 'static>(
    monitor: &State<'_, Arc<ResourceMonitor>>,
    work: impl FnOnce(&ResourceMonitor) -> T + Send + 'static,
) -> Result<T, String> {
    let monitor = Arc::clone(monitor);
    tauri::async_runtime::spawn_blocking(move || work(&monitor))
        .await
        .map_err(|_| "resource monitor stopped unexpectedly".to_owned())
}

#[tauri::command]
pub(crate) async fn get_resource_telemetry_snapshot(
    monitor: State<'_, Arc<ResourceMonitor>>,
) -> Result<ResourceSnapshot, String> {
    blocking(&monitor, ResourceMonitor::sample).await
}

#[tauri::command]
pub(crate) async fn get_resource_telemetry_history(
    monitor: State<'_, Arc<ResourceMonitor>>,
    window_ms: u64,
) -> Result<ResourceHistoryResponse, String> {
    blocking(&monitor, move |monitor| monitor.query_history(window_ms)).await
}

#[tauri::command]
pub(crate) async fn set_resource_monitor_active(
    monitor: State<'_, Arc<ResourceMonitor>>,
    active: bool,
) -> Result<(), String> {
    blocking(&monitor, move |monitor| monitor.set_active(active)).await
}
