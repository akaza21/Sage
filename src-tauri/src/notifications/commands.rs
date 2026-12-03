use super::{Notifications, receipts, visibility::VisibilityUpdate};
use crate::{settings_store::NotificationPreference, state::AppState};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub async fn get_notification_preference(
    state: State<'_, AppState>,
) -> Result<NotificationPreference, String> {
    let settings = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        settings
            .notification_preference()
            .map_err(|_| "notification preference unavailable".into())
    })
    .await
    .map_err(|_| "notification preference unavailable".to_owned())?
}

#[tauri::command]
pub async fn set_notification_preference(
    app: AppHandle,
    value: NotificationPreference,
) -> Result<NotificationPreference, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let notifications = app.state::<Notifications>();
        let value = state
            .settings
            .set_notification_preference(value)
            .map_err(|_| "notification preference could not be saved".to_owned())?;
        notifications.apply(&app, &state.database.connection(), value);
        Ok(value)
    })
    .await
    .map_err(|_| "notification preference could not be saved".to_owned())?
}

#[tauri::command]
pub async fn begin_notification_visibility(app: AppHandle) -> u64 {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Notifications>()
            .visibility
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reset()
    })
    .await
    .unwrap_or(0)
}

#[tauri::command]
pub async fn report_notification_visibility(
    app: AppHandle,
    update: VisibilityUpdate,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let app_state = app.state::<AppState>();
        let state = app.state::<Notifications>();
        // The Chats shown are also those whose idle runtime is kept longest.
        let shown = update.shown_chats();
        state
            .visibility
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .update(update)?;
        app_state.acp.set_shown_chats(shown);
        Ok(())
    })
    .await
    .map_err(|_| "notification visibility unavailable".to_owned())?
}

#[tauri::command]
pub async fn take_notification_chat(app: AppHandle) -> Result<Option<receipts::OpenChat>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let notifications = app.state::<Notifications>();
        let id = notifications.pending_open.swap(0, Ordering::AcqRel);
        if id == 0 {
            return Ok(None);
        }
        receipts::target(&state.database.connection(), id)
            .map_err(|_| "notification chat unavailable".into())
    })
    .await
    .map_err(|_| "notification chat unavailable".to_owned())?
}
