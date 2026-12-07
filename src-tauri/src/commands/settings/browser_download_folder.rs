use std::path::{Path, PathBuf};

use sage_core::error::AppResult;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::state::AppState;
use sage_browser::{
    DownloadDeadline as Deadline, DownloadExecutor as Executor,
    admit_download_folder_before as admit_folder_before, download_executor,
};
use sage_workbench_store::{DownloadFolderRecord, SettingsStore};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DownloadFolderView {
    pub(crate) path: Option<String>,
    pub(crate) available: bool,
    pub(crate) revision: i64,
}

pub(crate) async fn folder_view(store: &SettingsStore) -> AppResult<DownloadFolderView> {
    let stored = store.browser_download_folder_record()?;
    Ok(view_with_probe(stored, download_executor(), admit_folder_before).await)
}

async fn view_with_probe(
    stored: DownloadFolderRecord,
    executor: &Executor,
    probe: impl FnOnce(&Path, Deadline) -> Option<PathBuf> + Send + 'static,
) -> DownloadFolderView {
    let available = if let Some(path) = stored.path.clone() {
        executor.probe(path, probe).await.is_some()
    } else {
        false
    };
    DownloadFolderView {
        available,
        path: stored.path.map(|path| path.to_string_lossy().into_owned()),
        revision: stored.revision,
    }
}

pub(crate) async fn remember_folder(store: &SettingsStore, chosen: &Path) -> Result<(), String> {
    remember_with_probe(store, chosen, download_executor(), admit_folder_before).await
}

async fn remember_with_probe(
    store: &SettingsStore,
    chosen: &Path,
    executor: &Executor,
    probe: impl FnOnce(&Path, Deadline) -> Option<PathBuf> + Send + 'static,
) -> Result<(), String> {
    let revision = store
        .browser_download_folder_record()
        .map_err(|error| error.to_string())?
        .revision;
    let folder = executor
        .probe(chosen.to_owned(), probe)
        .await
        .ok_or("That folder can't be used for downloads. Choose a folder you can write to.")?;
    if !store
        .set_browser_download_folder_if(revision, &folder)
        .map_err(|error| error.to_string())?
    {
        return Err(
            "The download folder changed while checking it. Choose the folder again.".into(),
        );
    }
    Ok(())
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows build uses it")
)]
pub(crate) async fn remember_first_choice(
    store: &SettingsStore,
    revision: i64,
    chosen: &Path,
) -> bool {
    let Some(folder) = chosen.parent() else {
        return false;
    };
    download_executor()
        .probe(folder.to_owned(), admit_folder_before)
        .await
        .is_some_and(|folder| {
            store
                .set_browser_download_folder_if(revision, &folder)
                .unwrap_or(false)
        })
}

pub(crate) fn emit_folder_changed(app: &AppHandle, store: &SettingsStore) {
    if let Ok(stored) = store.browser_download_folder_record() {
        let view = DownloadFolderView {
            available: stored.path.is_some(),
            path: stored.path.map(|path| path.to_string_lossy().into_owned()),
            revision: stored.revision,
        };
        let _ = app.emit_to("main", FOLDER_CHANGED, view);
    }
}

pub(crate) const FOLDER_CHANGED: &str = "browser:download-folder";

#[tauri::command]
pub(crate) async fn browser_download_folder(
    state: State<'_, AppState>,
) -> Result<DownloadFolderView, String> {
    folder_view(&state.settings)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn browser_choose_download_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DownloadFolderView, String> {
    let view = folder_view(&state.settings)
        .await
        .map_err(|error| error.to_string())?;
    let start = view.path.filter(|_| view.available);
    let mut dialog = app.dialog().file().set_title("Choose download folder");
    if let Some(window) = app.get_window("main") {
        dialog = dialog.set_parent(&window);
    }
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder())
        .await
        .map_err(|error| error.to_string())?;
    if let Some(path) = picked.and_then(|file| file.into_path().ok()) {
        remember_folder(&state.settings, &path).await?;
        emit_folder_changed(&app, &state.settings);
    }
    folder_view(&state.settings)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn browser_reset_download_folder(
    state: State<'_, AppState>,
) -> Result<DownloadFolderView, String> {
    reset_folder(&state.settings, download_executor()).map_err(|error| error.to_string())?;
    folder_view(&state.settings)
        .await
        .map_err(|error| error.to_string())
}

fn reset_folder(store: &SettingsStore, executor: &Executor) -> AppResult<()> {
    executor.cancel_probes();
    store.clear_browser_download_folder()
}

#[cfg(test)]
mod tests;
