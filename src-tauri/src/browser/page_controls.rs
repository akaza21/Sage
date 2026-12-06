use std::time::Instant;

use tauri::{AppHandle, Manager, State, Webview};

use super::{BrowserState, BrowserTabs, platform, platform::BrowserPlatformBridge};
use sage_browser::admission::admit_url;

fn dispatch_user_print<T, R>(
    tabs: &BrowserTabs<T>,
    tab_id: &str,
    show_dialog: impl FnOnce(&T) -> Result<R, String>,
) -> Result<R, String> {
    tabs.openable_url(tab_id)?;
    let handle = tabs.handle(tab_id).ok_or("browser tab unavailable")?;
    show_dialog(handle)
}

#[tauri::command]
pub(crate) async fn browser_print(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<(), String> {
    let _ = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    let (webview, revision) = {
        let tabs = state.tabs.lock().map_err(|_| "browser unavailable")?;
        dispatch_user_print(&tabs, &tab_id, |webview| {
            let revision = tabs
                .snapshot(&tab_id)
                .ok_or("browser tab unavailable")?
                .revision;
            Ok((webview.clone(), revision))
        })?
    };
    platform::native_print(webview, revision).await
}

fn active_webview(state: &State<'_, BrowserState>, tab_id: &str) -> Result<Webview, String> {
    state
        .tabs
        .lock()
        .map_err(|error| error.to_string())?
        .handle(tab_id)
        .cloned()
        .ok_or_else(|| "browser tab unavailable".into())
}

#[tauri::command]
pub(crate) async fn browser_hide(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    cover: Option<bool>,
) -> Result<Option<String>, String> {
    let covering = cover == Some(true);
    super::state_query::wait_until_not_opening(&state, &tab_id).await?;
    let webview = match active_webview(&state, &tab_id) {
        Ok(webview) => webview,
        Err(error) => {
            let hibernated_snapshot = state.tabs.lock().ok().and_then(|tabs| {
                tabs.hibernated
                    .get(&tab_id)
                    .map(|saved| covering.then(|| saved.cover_snapshot.clone()).flatten())
            });
            if let Some(snapshot) = hibernated_snapshot {
                return Ok(snapshot);
            }
            return Err(error);
        }
    };
    let visibility = state
        .page_visibility_for_tab(&tab_id)
        .ok_or("browser tab unavailable")?;
    let hide_generation = visibility.next_generation();
    let snapshot = if covering {
        let cached = state.tabs.lock().ok().and_then(|tabs| {
            tabs.entries
                .get(&tab_id)
                .and_then(|t| t.cover_snapshot.clone())
        });
        if let Some(cached) = cached {
            Some(cached)
        } else {
            let snap_view = webview.clone();
            let captured = tauri::async_runtime::spawn_blocking(move || {
                platform::bridge().capture_cover_snapshot(&snap_view)
            })
            .await
            .ok()
            .flatten();
            if let Some(ref data_url) = captured
                && visibility.is_current_generation(hide_generation)
                && let Ok(mut tabs) = state.tabs.lock()
                && let Some(tab) = tabs.entries.get_mut(&tab_id)
            {
                tab.cover_snapshot = Some(data_url.clone());
            }
            captured
        }
    } else {
        None
    };
    if !visibility.is_current_generation(hide_generation) {
        return Ok(None);
    }
    if let Ok(mut tabs) = state.tabs.lock() {
        tabs.mark_hidden(&tab_id, covering, Instant::now());
    }
    // A toolbar popover only covers the page for a moment, so Annotate stays
    // on; any other hide ends it.
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let stale = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stale_flag = stale.clone();
    app.clone()
        .run_on_main_thread(move || {
            if !visibility.is_current_generation(hide_generation) {
                stale_flag.store(true, std::sync::atomic::Ordering::Release);
                let _ = sender.send(Ok(()));
                return;
            }
            visibility.hide();
            if !covering {
                visibility.sleep();
                platform::bridge().set_memory_target(&webview, true);
                app.state::<crate::state::AppState>()
                    .acp
                    .suspend_browser_tab(&tab_id);
            }
            let state = app.state::<BrowserState>();
            if let Some(exit) = state.annotate.hiding(&tab_id, covering) {
                super::annotate::leave(&app, &tab_id, exit);
            }
            let _ = sender.send(webview.hide().map_err(|error| error.to_string()));
        })
        .map_err(|error| error.to_string())?;
    receiver
        .await
        .map_err(|_| "browser hide unavailable".to_owned())??;
    if stale.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(None);
    }
    Ok(snapshot)
}

#[tauri::command]
pub(crate) async fn browser_navigate(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    url: String,
) -> Result<(), String> {
    let url = admit_url(&url).map_err(str::to_owned)?;
    let webview = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    state
        .downloads
        .lock()
        .map_err(|error| error.to_string())?
        .request_user_navigation(&tab_id, url.as_str());
    if let Err(error) = webview.navigate(url) {
        if let Ok(mut downloads) = state.downloads.lock() {
            downloads.cancel_user_navigation(&tab_id);
        }
        return Err(error.to_string());
    }
    Ok(())
}

fn admitted_zoom(percent: u16) -> Result<f64, String> {
    if !(25..=500).contains(&percent) {
        return Err("browser zoom must be between 25% and 500%".into());
    }
    Ok(f64::from(percent) / 100.0)
}

#[tauri::command]
pub(crate) async fn browser_zoom(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    percent: u16,
) -> Result<Option<String>, String> {
    let scale = admitted_zoom(percent)?;
    let webview = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    webview.set_zoom(scale).map_err(|error| error.to_string())?;
    let (updated, covered) = {
        let mut tabs = state.tabs.lock().map_err(|error| error.to_string())?;
        let updated = tabs.set_zoom_percent(&tab_id, percent);
        let covered = tabs.entries.get(&tab_id).is_some_and(|tab| tab.covered);
        (updated, covered)
    };
    if !updated {
        return Err("browser tab unavailable".into());
    }
    if !covered {
        return Ok(None);
    }
    // Give the renderer a beat to apply the new zoom factor before capturing
    // the refreshed cover snapshot behind an open toolbar menu.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let snap_view = webview.clone();
    let captured = tauri::async_runtime::spawn_blocking(move || {
        platform::bridge().capture_cover_snapshot(&snap_view)
    })
    .await
    .ok()
    .flatten();
    if let Some(ref data_url) = captured
        && let Ok(mut tabs) = state.tabs.lock()
        && let Some(tab) = tabs.entries.get_mut(&tab_id)
        && tab.covered
        && tab.zoom_percent == percent
    {
        tab.cover_snapshot = Some(data_url.clone());
    }
    Ok(captured)
}

#[tauri::command]
pub(crate) async fn browser_open_external(
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<(), String> {
    let url = {
        let tabs = state.tabs.lock().map_err(|error| error.to_string())?;
        if let Some(hibernated) = tabs.hibernated.get(&tab_id) {
            hibernated
                .url
                .clone()
                .ok_or_else(|| "browser page has no committed URL".to_owned())?
        } else {
            tabs.openable_url(&tab_id)?
        }
    };
    let url = admit_url(&url).map_err(str::to_owned)?;
    platform::bridge().open_external(url.as_str())
}

/// Admitted the same way as a browser tab's URL.
pub(crate) fn open_external_link(url: &str) -> Result<(), String> {
    let url = admit_url(url).map_err(str::to_owned)?;
    platform::bridge().open_external(url.as_str())
}

#[tauri::command]
pub(crate) async fn browser_find(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    action: String,
    query: Option<String>,
) -> Result<(), String> {
    validate_find(&action, query.as_deref())?;
    let webview = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    platform::native_find(webview, action, query).await
}

fn validate_find(action: &str, query: Option<&str>) -> Result<(), String> {
    if !matches!(action, "start" | "next" | "previous" | "stop") {
        return Err("unknown browser find action".into());
    }
    if action == "start" {
        let text = query.ok_or("find text is required")?;
        if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
            return Err("invalid browser find text".into());
        }
    } else if query.is_some() {
        return Err("find text is only accepted when starting a search".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{admitted_zoom, validate_find};
    use crate::browser::BrowserTabs;

    #[test]
    fn print_only_dispatches_for_a_committed_loaded_page() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 1, false);
        let mut shown = 0;
        assert!(
            super::dispatch_user_print(&tabs, "browser-1", |_| {
                shown += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(shown, 0);
        assert!(tabs.start_navigation("browser-1", 1, "https://example.com/"));
        assert!(
            super::dispatch_user_print(&tabs, "browser-1", |_| {
                shown += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(shown, 0);
        assert!(tabs.finish_navigation("browser-1", 1, Some("https://example.com/")));
        super::dispatch_user_print(&tabs, "browser-1", |_| {
            shown += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(shown, 1);
    }

    #[test]
    fn zoom_is_bounded_to_supported_range() {
        assert_eq!(admitted_zoom(25).unwrap(), 0.25);
        assert_eq!(admitted_zoom(50).unwrap(), 0.5);
        assert_eq!(admitted_zoom(77).unwrap(), 0.77);
        assert_eq!(admitted_zoom(100).unwrap(), 1.0);
        assert_eq!(admitted_zoom(200).unwrap(), 2.0);
        assert_eq!(admitted_zoom(500).unwrap(), 5.0);
        for invalid in [0, 24, 501, u16::MAX] {
            assert!(admitted_zoom(invalid).is_err());
        }
    }

    #[test]
    fn changing_zoom_invalidates_cached_cover_snapshot() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 1, false);
        tabs.entries.get_mut("browser-1").unwrap().cover_snapshot =
            Some("data:image/jpeg;base64,AAAA".into());
        assert!(tabs.set_zoom_percent("browser-1", 75));
        assert_eq!(tabs.entries["browser-1"].zoom_percent, 75);
        assert!(tabs.entries["browser-1"].cover_snapshot.is_none());
    }

    #[test]
    fn find_requires_one_bounded_term_only_for_start() {
        assert!(validate_find("start", Some("example")).is_ok());
        assert!(validate_find("next", None).is_ok());
        assert!(validate_find("previous", None).is_ok());
        assert!(validate_find("stop", None).is_ok());
        for (action, query) in [
            ("start", None),
            ("start", Some("")),
            ("start", Some("one\ntwo")),
            (
                "start",
                Some(
                    "long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated long term repeated",
                ),
            ),
            ("next", Some("term")),
            ("unknown", None),
        ] {
            assert!(validate_find(action, query).is_err());
        }
    }
}
