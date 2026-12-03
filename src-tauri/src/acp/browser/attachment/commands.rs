use serde::Serialize;
use tauri::Manager;

use crate::{browser::BrowserState, state::AppState};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserAttachmentStatus {
    tab_id: String,
    url: String,
}

#[tauri::command]
pub(crate) async fn attach_browser_tab(
    app: tauri::AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
    tab_id: String,
) -> Result<BrowserAttachmentStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let browser = app.state::<BrowserState>();
        let (url, revision) = browser.settled_tab(&tab_id)?;
        state
            .acp
            .attach_browser_tab(project_id, chat_id, &tab_id, &url, revision)
            .map_err(|_| "browser tab attachment unavailable".to_owned())?;
        Ok(BrowserAttachmentStatus { tab_id, url })
    })
    .await
    .map_err(|_| "browser tab attachment unavailable".to_owned())?
}

#[tauri::command]
pub(crate) async fn detach_browser_tab(
    app: tauri::AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .acp
            .detach_browser_tab(&project_id, &chat_id)
            .map_err(|_| "browser tab attachment unavailable".to_owned())
    })
    .await
    .map_err(|_| "browser tab attachment unavailable".to_owned())?
}

#[tauri::command]
pub(crate) async fn stop_browser_tab(app: tauri::AppHandle, tab_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let browser = app.state::<BrowserState>();
        if browser.webview_for_tab(&tab_id).is_none() {
            return Err("browser tab unavailable".to_owned());
        }
        state.acp.revoke_browser_tab(&tab_id);
        Ok(())
    })
    .await
    .map_err(|_| "browser tab unavailable".to_owned())?
}

#[tauri::command]
pub(crate) async fn browser_attachment_status(
    app: tauri::AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
) -> Option<BrowserAttachmentStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let browser = app.state::<BrowserState>();
        let lease = state.acp.browser_attachment(&project_id, &chat_id)?;
        let (url, revision) = browser.settled_tab(&lease.tab_label).ok()?;
        if url != lease.url || revision != lease.tab_revision {
            return None;
        }
        Some(BrowserAttachmentStatus {
            tab_id: lease.tab_label,
            url,
        })
    })
    .await
    .ok()
    .flatten()
}
