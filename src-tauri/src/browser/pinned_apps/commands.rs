use serde::Deserialize;
use tauri::{AppHandle, Emitter, State};

use super::{PinnedAppOpenResult, PinnedAppView};
use crate::browser::{BrowserState, lifecycle, residency};
use sage_core::time::now_millis;
use sage_workbench_store::{
    PinnedAppAccess, PinnedAppIconKind, PinnedAppPatch, PinnedAppRecord, PinnedAppScope,
    canonical_app_origin as canonical_origin, default_access_for_url,
    sanitize_pinned_app_title as sanitize_title, validate_pinned_app_icon as validate_icon,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PinAppInput {
    pub tab_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub icon_kind: Option<PinnedAppIconKind>,
    pub icon_value: Option<String>,
    pub scope: Option<PinnedAppScope>,
    pub project_id: Option<String>,
    pub agent_access: Option<PinnedAppAccess>,
    pub keep_alive: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UpdatePinnedAppInput {
    pub app_id: String,
    pub title: Option<String>,
    pub icon_kind: Option<PinnedAppIconKind>,
    pub icon_value: Option<Option<String>>,
    pub scope: Option<PinnedAppScope>,
    pub project_id: Option<Option<String>>,
    pub agent_access: Option<PinnedAppAccess>,
    pub keep_alive: Option<bool>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn emit_pinned_apps_changed(app: &AppHandle) {
    let _ = app.emit_to("main", "browser:pinned-apps-changed", ());
}

#[tauri::command]
pub(crate) async fn browser_pinned_apps_list(
    state: State<'_, BrowserState>,
    project_id: Option<String>,
) -> Result<Vec<PinnedAppView>, String> {
    let store = state.pinned_apps.store();
    let records = store.list_for_project(project_id.as_deref()).map_err(err)?;
    let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
    Ok(records
        .into_iter()
        .map(|record| state.pinned_apps.view_for(&tabs, record))
        .collect())
}

#[tauri::command]
pub(crate) async fn browser_pinned_app_pin(
    app: AppHandle,
    state: State<'_, BrowserState>,
    input: PinAppInput,
) -> Result<PinnedAppView, String> {
    let (tab_url, tab_title, tab_favicon, live_tab) = if let Some(ref tab_id) = input.tab_id {
        let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
        if let Some(snap) = tabs.snapshot(tab_id) {
            (
                snap.committed_url,
                snap.title,
                snap.favicon,
                Some(tab_id.clone()),
            )
        } else if let Some(hib) = tabs.hibernated.get(tab_id) {
            (
                hib.url.clone(),
                hib.title.clone(),
                hib.favicon.clone(),
                Some(tab_id.clone()),
            )
        } else {
            (None, None, None, None)
        }
    } else {
        (None, None, None, None)
    };

    let raw_url = input
        .url
        .filter(|u| !u.trim().is_empty())
        .or(tab_url)
        .ok_or("a valid HTTP(S) URL is required to pin an app")?;
    let (parsed, allowed_origin) = canonical_origin(raw_url.trim()).map_err(err)?;
    let host = parsed.host_str().unwrap_or("App");
    let raw_title = input
        .title
        .filter(|t| !t.trim().is_empty())
        .or(tab_title)
        .unwrap_or_else(|| host.to_owned());
    let title = sanitize_title(&raw_title, host);

    let (icon_kind, icon_value) = if let Some(kind) = input.icon_kind {
        let val = validate_icon(kind, input.icon_value).map_err(err)?;
        (kind, val)
    } else if let Some(fav) = tab_favicon
        .and_then(|f| validate_icon(PinnedAppIconKind::Favicon, Some(f)).ok())
        .flatten()
    {
        (PinnedAppIconKind::Favicon, Some(fav))
    } else {
        let mono = title
            .chars()
            .find(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase().to_string());
        (PinnedAppIconKind::Monogram, mono)
    };

    let scope = input.scope.unwrap_or(PinnedAppScope::Global);
    let project_id = match scope {
        PinnedAppScope::Global => None,
        PinnedAppScope::Project => {
            let pid = input
                .project_id
                .filter(|p| !p.trim().is_empty())
                .ok_or("project-scoped pinned app requires a projectId")?;
            Some(pid)
        }
    };
    let agent_access = input
        .agent_access
        .unwrap_or_else(|| default_access_for_url(&parsed));
    let keep_alive = input.keep_alive.unwrap_or(false);
    let now = now_millis();
    let app_id = format!("app_{}", uuid::Uuid::new_v4().simple());

    let store = state.pinned_apps.store();
    if let Some(ref tab_id) = live_tab
        && let Some(existing_app_id) = state.pinned_apps.bound_app_for_tab(tab_id)
        && let Some(existing) = store.get(&existing_app_id).map_err(err)?
    {
        let tabs = state.tabs.lock().map_err(err)?;
        return Ok(state.pinned_apps.view_for(&tabs, existing));
    }

    let record = store
        .insert(PinnedAppRecord {
            id: app_id.clone(),
            title,
            url: parsed.to_string(),
            allowed_origin,
            icon_kind,
            icon_value,
            scope,
            project_id,
            agent_access,
            keep_alive,
            sort_order: 0,
            last_active_at: now,
            created_at: now,
        })
        .map_err(err)?;

    if let Some(ref tab_id) = live_tab {
        state.pinned_apps.bind_tab(&app_id, tab_id);
        if keep_alive && let Ok(mut tabs) = state.tabs.lock() {
            tabs.set_keep_alive(tab_id, true);
        }
    }

    emit_pinned_apps_changed(&app);
    let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
    Ok(state.pinned_apps.view_for(&tabs, record))
}

#[tauri::command]
pub(crate) async fn browser_pinned_app_update(
    app: AppHandle,
    state: State<'_, BrowserState>,
    input: UpdatePinnedAppInput,
) -> Result<PinnedAppView, String> {
    let store = state.pinned_apps.store();
    let record = store
        .update(
            &input.app_id,
            PinnedAppPatch {
                title: input.title,
                icon_kind: input.icon_kind,
                icon_value: input.icon_value,
                scope: input.scope,
                project_id: input.project_id,
                agent_access: input.agent_access,
                keep_alive: input.keep_alive,
            },
        )
        .map_err(err)?;
    if let Some(bound_tab) = state.pinned_apps.bound_tab(&record.id)
        && let Ok(mut tabs) = state.tabs.lock()
    {
        tabs.set_keep_alive(&bound_tab, record.keep_alive);
    }
    emit_pinned_apps_changed(&app);
    let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
    Ok(state.pinned_apps.view_for(&tabs, record))
}

#[tauri::command]
pub(crate) async fn browser_pinned_app_reorder(
    app: AppHandle,
    state: State<'_, BrowserState>,
    ordered_ids: Vec<String>,
    project_id: Option<String>,
) -> Result<Vec<PinnedAppView>, String> {
    state
        .pinned_apps
        .store()
        .reorder(&ordered_ids)
        .map_err(err)?;
    emit_pinned_apps_changed(&app);
    browser_pinned_apps_list(state, project_id).await
}

#[tauri::command]
pub(crate) async fn browser_pinned_app_unpin(
    app: AppHandle,
    state: State<'_, BrowserState>,
    app_id: String,
) -> Result<(), String> {
    if let Some(bound_tab) = state.pinned_apps.unbind_app(&app_id)
        && let Ok(mut tabs) = state.tabs.lock()
    {
        tabs.set_keep_alive(&bound_tab, false);
    }
    state.pinned_apps.store().delete(&app_id).map_err(err)?;
    emit_pinned_apps_changed(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn browser_pinned_app_open(
    app: AppHandle,
    state: State<'_, BrowserState>,
    app_id: String,
) -> Result<PinnedAppOpenResult, String> {
    let store = state.pinned_apps.store();
    let record = store
        .get(&app_id)
        .map_err(err)?
        .ok_or("pinned app not found")?;

    let existing_tab = state.pinned_apps.bound_tab(&app_id).filter(|tab_id| {
        state.tabs.lock().ok().is_some_and(|tabs| {
            tabs.entries.contains_key(tab_id) || tabs.hibernated.contains_key(tab_id)
        })
    });

    let (tab_id, created) = if let Some(tab_id) = existing_tab {
        let _ = residency::ensure_live_tab(&app, &state, &tab_id).await?;
        (tab_id, false)
    } else {
        let tab_id =
            lifecycle::open_browser_tab(app.clone(), &state, Some(record.url.clone()), false)
                .await?;
        state.pinned_apps.bind_tab(&app_id, &tab_id);
        if record.keep_alive
            && let Ok(mut tabs) = state.tabs.lock()
        {
            tabs.set_keep_alive(&tab_id, true);
        }
        (tab_id, true)
    };

    let _ = store.touch_active(&app_id, None, None);
    let updated = store.get(&app_id).map_err(err)?.unwrap_or(record);
    emit_pinned_apps_changed(&app);
    let tabs = state.tabs.lock().map_err(|e| e.to_string())?;
    let view = state.pinned_apps.view_for(&tabs, updated);
    Ok(PinnedAppOpenResult {
        app: view,
        tab_id,
        created,
    })
}
