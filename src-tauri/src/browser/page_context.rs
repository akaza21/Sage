#[cfg(windows)]
use tauri::Manager;
use tauri::{AppHandle, State};

use super::BrowserState;

#[tauri::command]
pub(crate) async fn browser_page_context(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    expected_revision: String,
) -> Result<serde_json::Value, String> {
    if !valid_page_context_tab_id(&tab_id) {
        return Err("invalid browser tab id".into());
    }
    #[cfg(windows)]
    {
        let webview = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
        let result = tauri::async_runtime::spawn_blocking(move || {
            let browser_state = webview.app_handle().state::<BrowserState>();
            super::devtools::capture_page_context(&browser_state, &tab_id, &expected_revision)
        })
        .await
        .map_err(|_| "browser page capture unavailable")??;
        serde_json::to_value(result).map_err(|_| "browser page capture unavailable".into())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, state, tab_id, expected_revision);
        Err("browser page capture is only available on Windows".into())
    }
}

use sage_acp_service::browser::valid_page_context_tab_id;

#[cfg(test)]
mod tests {
    use sage_acp_service::browser::valid_page_context_tab_id;

    #[test]
    fn rejects_noncanonical_or_oversized_tab_ids() {
        assert!(valid_page_context_tab_id("browser-1"));
        assert!(!valid_page_context_tab_id("browser-0"));
        assert!(!valid_page_context_tab_id("browser-01"));
        assert!(!valid_page_context_tab_id("browser-1/../secret"));
        assert!(!valid_page_context_tab_id(&format!(
            "browser-{}",
            "1".repeat(57)
        )));
    }
}
