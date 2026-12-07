use serde::Serialize;
use tauri::{AppHandle, State, Window};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use uuid::Uuid;

use super::confirm::confirm_user;
use sage_browser::{
    CLIPBOARD_CLEAR_AFTER, MergeCounts, PasswordSecret as Secret, PasswordsOverview,
    PasswordsState, PendingClipboardClear, VaultError, VaultResult, clipboard_clear_due,
    expire_clipboard, report_clipboard_failure,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportReport {
    #[serde(flatten)]
    counts: MergeCounts,
    skipped: u32,
    file_name: String,
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> VaultResult<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn credential_id(id: &str) -> Result<String, String> {
    Uuid::parse_str(id)
        .map(|id| id.to_string())
        .map_err(|_| VaultError::NotFound.to_string())
}

#[tauri::command]
pub(crate) async fn browser_passwords(
    state: State<'_, PasswordsState>,
    query: String,
) -> Result<PasswordsOverview, String> {
    let passwords = state.inner().clone();
    blocking(move || passwords.overview(&query)).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_import_csv(
    app: AppHandle,
    window: Window,
    state: State<'_, PasswordsState>,
) -> Result<Option<ImportReport>, String> {
    let run = state.begin_import().map_err(|error| error.to_string())?;
    let dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Import passwords from a CSV file")
        .add_filter("CSV", &["csv"]);
    blocking(move || {
        let Some(selected) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        if run.cancelled() {
            return Ok(None);
        }
        let path = selected
            .into_path()
            .map_err(|_| VaultError::Invalid("Choose a file on this computer."))?;
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (counts, skipped) = match run.import(path) {
            Err(VaultError::Cancelled) => return Ok(None),
            imported => imported?,
        };
        Ok(Some(ImportReport {
            counts,
            skipped,
            file_name,
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn browser_passwords_cancel_import(
    state: State<'_, PasswordsState>,
) -> Result<bool, String> {
    let cancel = state.cancel_import_request();
    blocking(move || Ok(cancel())).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_delete_imported_file(
    state: State<'_, PasswordsState>,
) -> Result<(), String> {
    let passwords = state.inner().clone();
    blocking(move || passwords.delete_imported_file()).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_update(
    state: State<'_, PasswordsState>,
    id: String,
    username: String,
    password: Option<Secret>,
) -> Result<(), String> {
    let id = credential_id(&id)?;
    let passwords = state.inner().clone();
    blocking(move || passwords.update(&id, &username, password.as_ref())).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_delete(
    state: State<'_, PasswordsState>,
    id: String,
) -> Result<(), String> {
    let id = credential_id(&id)?;
    let passwords = state.inner().clone();
    blocking(move || passwords.delete(&id)).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_delete_all(
    state: State<'_, PasswordsState>,
) -> Result<(), String> {
    let passwords = state.inner().clone();
    blocking(move || passwords.delete_all()).await
}

#[tauri::command]
pub(crate) async fn browser_passwords_reveal(
    window: Window,
    state: State<'_, PasswordsState>,
    id: String,
) -> Result<String, String> {
    let id = credential_id(&id)?;
    let passwords = state.inner().clone();
    blocking(move || {
        passwords.check_readable(&id)?;
        confirm_user(&window, "Sage wants to show a saved password.")?;
        Ok(passwords.password(&id)?.expose().to_owned())
    })
    .await
}

#[tauri::command]
pub(crate) async fn browser_passwords_copy(
    window: Window,
    state: State<'_, PasswordsState>,
    id: String,
) -> Result<(), String> {
    let id = credential_id(&id)?;
    let passwords = state.inner().clone();
    let owner = window.clone();
    let generation = blocking(move || {
        passwords.check_readable(&id)?;
        confirm_user(&window, "Sage wants to copy a saved password.")?;
        copy_concealed(&window, passwords.password(&id)?, passwords.pending_clear())
    })
    .await?;
    let pending = state.pending_clear();
    let expiry = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLIPBOARD_CLEAR_AFTER).await;
        let reporter = owner.clone();
        let cleared = tauri::async_runtime::spawn_blocking(move || {
            expire_clipboard(
                || clipboard_clear_due(&pending, Some(generation)),
                |message| clipboard_warning(&owner, message),
            );
        })
        .await;
        if let Err(error) = cleared {
            report_clipboard_failure(&error.to_string(), |message| {
                clipboard_warning(&reporter, message);
            });
        }
    });
    state.replace_copy_expiry(generation, expiry.inner().abort_handle());
    Ok(())
}

#[cfg(windows)]
fn copy_concealed(
    owner: &Window,
    password: Secret,
    pending: std::sync::Arc<PendingClipboardClear>,
) -> VaultResult<u64> {
    let unavailable = || VaultError::Invalid("Sage's window is not available.");
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let window = owner.clone();
    owner
        .run_on_main_thread(move || {
            let result = window
                .hwnd()
                .map_err(|_| unavailable())
                .and_then(|hwnd| sage_browser::copy_concealed(hwnd, password, &pending));
            let _ = sender.send(result);
        })
        .map_err(|_| unavailable())?;
    receiver.recv().map_err(|_| unavailable())?
}

#[cfg(not(windows))]
fn copy_concealed(
    _owner: &Window,
    _password: Secret,
    _pending: std::sync::Arc<PendingClipboardClear>,
) -> VaultResult<u64> {
    Err(VaultError::Unsupported)
}

fn clipboard_warning(owner: &Window, message: &str) {
    owner
        .dialog()
        .message(message)
        .title("Sage clipboard cleanup failed")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}
