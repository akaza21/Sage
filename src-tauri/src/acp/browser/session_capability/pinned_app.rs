use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use super::{SessionBrowserCapability, attached};
use crate::{
    acp::{
        browser::{
            BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest, BrowserResult,
            BrowserScope, PinnedAppCallError, attachment::AttachmentLease,
            permission::BrowserPermissionGate,
        },
        service::browser_permission::ServiceBrowserPermissionDecider,
    },
    browser::{
        BrowserState,
        pinned_apps::{PinnedAppAccess, PinnedAppScope, canonical_origin},
    },
    state::AppState,
};

const MAX_LISTED_SURFACES: usize = 32;

struct AgentActiveGuard {
    app: AppHandle,
    app_id: String,
}

impl Drop for AgentActiveGuard {
    fn drop(&mut self) {
        self.app
            .state::<BrowserState>()
            .pinned_apps
            .set_agent_active(&self.app_id, false);
        let _ = self.app.emit_to("main", "browser:pinned-apps-changed", ());
    }
}

/// Automatically releases the scoped pinned-app lease when the call finishes,
/// keeping the pinned webview tab warm while preserving any user-takeover state.
struct PinnedAppLeaseGuard {
    app: AppHandle,
    tab_number: u64,
    lease: AttachmentLease,
}

impl Drop for PinnedAppLeaseGuard {
    fn drop(&mut self) {
        self.app
            .state::<AppState>()
            .acp
            .release_pinned_app_lease(self.tab_number, &self.lease);
    }
}

pub(super) fn list_surfaces(
    cap: &SessionBrowserCapability,
    include_chat_tabs: bool,
    include_pinned_apps: bool,
) -> Result<Value, BrowserFailure> {
    let app_state = cap.app.state::<AppState>();
    let browser = cap.app.state::<BrowserState>();
    let mut surfaces: Vec<Value> = Vec::new();

    if include_pinned_apps {
        let records = browser
            .pinned_apps
            .store()
            .list_for_project(Some(cap.project_id.as_str()))
            .map_err(|_| BrowserFailure::Unavailable)?;
        for record in records {
            if surfaces.len() >= MAX_LISTED_SURFACES {
                break;
            }
            if record.agent_access == PinnedAppAccess::Off {
                continue;
            }
            if record.scope == PinnedAppScope::Project
                && record.project_id.as_deref() != Some(cap.project_id.as_str())
            {
                continue;
            }
            let (lifecycle_state, _) = browser.pinned_app_lifecycle(&record.id);
            surfaces.push(json!({
                "surfaceKind": "pinnedApp",
                "appId": record.id,
                "title": record.title,
                "origin": record.allowed_origin,
                "url": record.url,
                "scope": record.scope,
                "agentAccess": record.agent_access,
                "lifecycleState": lifecycle_state,
            }));
        }
    }

    if include_chat_tabs
        && surfaces.len() < MAX_LISTED_SURFACES
        && let Some(lease) = app_state
            .acp
            .browser_attachment(&cap.project_id, &cap.chat_id)
    {
        let origin = url::Url::parse(&lease.url)
            .ok()
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        let lifecycle = if browser.tab_is_live(&lease.tab_label) {
            "active"
        } else {
            "cold"
        };
        surfaces.push(json!({
            "surfaceKind": "chatTab",
            "tabId": lease.tab_number,
            "origin": origin,
            "url": lease.url,
            "lifecycleState": lifecycle,
        }));
    }

    Ok(json!({ "surfaces": surfaces }))
}

pub(super) fn perform_pinned_app(
    cap: &mut SessionBrowserCapability,
    app_id: &str,
    command: &BrowserCommand,
) -> Result<BrowserResult, PinnedAppCallError> {
    if matches!(command, BrowserCommand::Cdp { .. }) {
        return Err(PinnedAppCallError::CdpDisallowed);
    }
    if matches!(command, BrowserCommand::OpenTab { .. }) {
        return Err(PinnedAppCallError::Failure(BrowserFailure::InvalidRequest));
    }

    let browser_state = cap.app.state::<BrowserState>();
    let app_lock = browser_state.pinned_apps.app_mutex(app_id);
    let _serialized = app_lock
        .lock()
        .map_err(|_| PinnedAppCallError::Failure(BrowserFailure::Unavailable))?;

    let record = browser_state
        .pinned_apps
        .store()
        .get(app_id)
        .map_err(|_| PinnedAppCallError::Failure(BrowserFailure::Unavailable))?
        .ok_or(PinnedAppCallError::Failure(BrowserFailure::Denied))?;

    if record.scope == PinnedAppScope::Project
        && record.project_id.as_deref() != Some(cap.project_id.as_str())
    {
        return Err(PinnedAppCallError::Failure(BrowserFailure::Denied));
    }
    match record.agent_access {
        PinnedAppAccess::Off => return Err(PinnedAppCallError::Failure(BrowserFailure::Denied)),
        PinnedAppAccess::ReadOnly => {
            if matches!(
                command,
                BrowserCommand::Act { .. } | BrowserCommand::Navigate { .. }
            ) {
                return Err(PinnedAppCallError::ReadOnlyBlocked);
            }
        }
        PinnedAppAccess::Interactive => {
            if let BrowserCommand::Navigate { url } = command {
                let (_, target_origin) = canonical_origin(url)
                    .map_err(|_| PinnedAppCallError::Failure(BrowserFailure::InvalidRequest))?;
                if target_origin != record.allowed_origin {
                    return Err(PinnedAppCallError::CrossOriginNavigateBlocked);
                }
            }
        }
    }

    let app_state = cap.app.state::<AppState>();
    let owner = app_state
        .acp
        .current_browser_owner(&cap.project_id, &cap.chat_id, &cap.session_id)
        .ok_or(PinnedAppCallError::Failure(BrowserFailure::Denied))?;

    if let Some(existing_tab) = browser_state.pinned_apps.bound_tab(app_id)
        && app_state.acp.browser_tab_under_user_control(&existing_tab)
    {
        return Err(PinnedAppCallError::Failure(BrowserFailure::UserControl));
    }

    browser_state.pinned_apps.set_agent_active(app_id, true);
    let _active_guard = AgentActiveGuard {
        app: cap.app.clone(),
        app_id: app_id.to_owned(),
    };
    let _ = cap.app.emit_to("main", "browser:pinned-apps-changed", ());

    let tab_label = ensure_pinned_app_tab(
        &cap.app,
        &browser_state,
        &record.id,
        &record.url,
        record.keep_alive,
    )
    .map_err(PinnedAppCallError::Failure)?;

    let (actual_url, revision) = wait_settled(&browser_state, &tab_label)
        .ok_or(PinnedAppCallError::Failure(BrowserFailure::Unavailable))?;
    let (_, actual_origin) =
        canonical_origin(&actual_url).map_err(|_| PinnedAppCallError::OriginMismatch)?;
    if actual_origin != record.allowed_origin {
        return Err(PinnedAppCallError::OriginMismatch);
    }

    let tab_number = tab_label
        .strip_prefix("browser-")
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or(PinnedAppCallError::Failure(BrowserFailure::Unavailable))?;

    let lease = app_state
        .acp
        .acquire_pinned_app_lease(&owner, &tab_label, &actual_url, revision)
        .map_err(PinnedAppCallError::Failure)?;
    let _lease_guard = PinnedAppLeaseGuard {
        app: cap.app.clone(),
        tab_number,
        lease: lease.clone(),
    };

    let scope = BrowserScope {
        session_id: cap.session_id.as_str().to_owned(),
        tab_id: tab_number,
    };
    let authority = lease
        .authority_for(&scope)
        .ok_or(PinnedAppCallError::Failure(if lease.user_controls() {
            BrowserFailure::UserControl
        } else {
            BrowserFailure::Denied
        }))?;
    let request = BrowserRequest {
        scope,
        command: command.clone(),
    };
    let native = attached::AttachedTabFactory::port(&mut cap.native, &cap.app, lease.clone());
    let decider = ServiceBrowserPermissionDecider {
        service: &app_state.acp,
        owner: owner.clone(),
        authority: authority.clone(),
        attachment: Some(lease),
    };
    let label_for_guard = tab_label.clone();
    let app_for_guard = cap.app.clone();
    let gate =
        BrowserPermissionGate::new(native, decider, authority).with_tab_revision_guard(move || {
            app_for_guard
                .state::<BrowserState>()
                .settled_tab(&label_for_guard)
                .is_ok_and(|(_, current)| current == revision)
        });
    let result = super::with_session_owner_guards(gate, cap.app.clone(), owner)
        .perform(&request)
        .map_err(PinnedAppCallError::Failure);
    let _ = browser_state
        .pinned_apps
        .store()
        .touch_active(app_id, Some(&actual_url), None);
    result
}

fn ensure_pinned_app_tab(
    app: &AppHandle,
    browser: &BrowserState,
    app_id: &str,
    url: &str,
    keep_alive: bool,
) -> Result<String, BrowserFailure> {
    let existing = browser
        .pinned_apps
        .bound_tab(app_id)
        .filter(|tab_id| browser.tab_exists(tab_id));
    if let Some(tab_id) = existing {
        tauri::async_runtime::block_on(crate::browser::residency::ensure_live_tab(
            app, browser, &tab_id,
        ))
        .map_err(|_| BrowserFailure::Unavailable)?;
        return Ok(tab_id);
    }
    let tab_id = tauri::async_runtime::block_on(crate::browser::lifecycle::open_agent_browser_tab(
        app.clone(),
        app.state::<BrowserState>(),
        url.to_owned(),
    ))
    .map_err(|error| {
        if error == "browser tab limit reached" || error == "browser tab labels exhausted" {
            BrowserFailure::Capacity
        } else {
            BrowserFailure::Unavailable
        }
    })?;
    browser.pinned_apps.bind_tab(app_id, &tab_id);
    if keep_alive {
        browser.set_tab_keep_alive(&tab_id, true);
    }
    Ok(tab_id)
}

fn wait_settled(browser: &BrowserState, tab_label: &str) -> Option<(String, u64)> {
    for _ in 0..400 {
        if let Ok(settled) = browser.settled_tab(tab_label) {
            return Some(settled);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}
