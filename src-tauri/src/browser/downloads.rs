use tauri::{AppHandle, Emitter, State};

use super::BrowserState;
use sage_browser::downloads::{DownloadView, NavigationProvenance, cancel_after_native};

#[cfg(windows)]
mod native;
pub(crate) mod show;
#[cfg(windows)]
pub(super) use native::{cancel_native, register_native};
#[cfg(test)]
#[path = "downloads/folder_settings_tests.rs"]
mod folder_settings_tests;

impl BrowserState {
    pub(super) fn user_navigation_started(&self, tab_id: &str, id: u64, url: &str) {
        if let Ok(mut downloads) = self.downloads.lock() {
            downloads.start_user_navigation(tab_id, id, url);
        }
    }

    pub(super) fn user_took_over(&self, tab_id: &str) {
        if let Ok(mut downloads) = self.downloads.lock() {
            downloads.set_provenance(tab_id, NavigationProvenance::User);
        }
    }

    pub(super) fn user_navigation_finished(&self, tab_id: &str, id: u64, success: bool) {
        if let Ok(mut downloads) = self.downloads.lock() {
            downloads.finish_user_navigation(tab_id, id, success);
        }
    }
}

#[tauri::command]
pub(crate) async fn browser_downloads(
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<Vec<DownloadView>, String> {
    super::state_query::wait_until_not_opening(&state, &tab_id).await?;
    if !state
        .tabs
        .lock()
        .map_err(|error| error.to_string())?
        .has_known_tab(&tab_id)
    {
        return Err("browser tab unavailable".into());
    }
    Ok(state
        .downloads
        .lock()
        .map_err(|error| error.to_string())?
        .views(&tab_id))
}

#[tauri::command]
pub(crate) async fn browser_cancel_download(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    id: u64,
) -> Result<(), String> {
    let webview = state
        .tabs
        .lock()
        .map_err(|error| error.to_string())?
        .entries
        .get(&tab_id)
        .map(|tab| tab.handle.clone())
        .ok_or("browser tab unavailable")?;
    let views = cancel_after_native(&state.downloads, &tab_id, id, || {
        #[cfg(windows)]
        cancel_native(&webview, vec![id])?;
        Ok::<(), String>(())
    })
    .map_err(|error| error.to_string())?;
    #[cfg(not(windows))]
    let _ = webview;
    let _ = app.emit_to(
        "main",
        "browser:downloads",
        serde_json::json!({
            "tabId": tab_id,
            "downloads": views,
        }),
    );
    Ok(())
}
