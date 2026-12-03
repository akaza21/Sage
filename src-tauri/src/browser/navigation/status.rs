use serde::Serialize;
use tauri::{AppHandle, Manager, State, Webview};

use super::{BrowserState, admit_url, emit_snapshot, navigation_state};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserNavigation {
    pub(crate) tab_id: String,
    pub(crate) url: String,
    pub(crate) title: Option<String>,
    pub(crate) favicon: Option<String>,
    pub(crate) revision: String,
    pub(crate) loading: bool,
    pub(crate) can_go_back: bool,
    pub(crate) can_go_forward: bool,
    pub(crate) zoom_percent: u16,
    pub(crate) device: Option<crate::browser::device::DeviceEmulation>,
    /// A reset failed and overrides may still be on; the toolbar shows a warning.
    pub(crate) device_unconfirmed: bool,
    pub(crate) error: Option<String>,
    pub(crate) print_unavailable_reason: Option<&'static str>,
    pub(crate) annotate_unavailable_reason: Option<&'static str>,
    pub(crate) device_unavailable_reason: Option<&'static str>,
}

pub(crate) async fn browser_status(
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<BrowserNavigation, String> {
    for attempt in 0..3u8 {
        let mut wake_waits = 0u16;
        let webview_or_hibernated = loop {
            enum Lookup {
                Live(Box<(Webview, super::super::BrowserSnapshot)>),
                Hibernated(Box<BrowserNavigation>),
                WaitOpening,
                Missing,
            }
            let lookup = {
                let tabs = state.tabs.lock().map_err(|error| error.to_string())?;
                if let Some(webview) = tabs.handle(&tab_id).cloned() {
                    let snapshot = tabs.snapshot(&tab_id).ok_or("browser tab unavailable")?;
                    Lookup::Live(Box::new((webview, snapshot)))
                } else if tabs.opening.contains(&tab_id) {
                    Lookup::WaitOpening
                } else if let Some(saved) = tabs.hibernated.get(&tab_id) {
                    let (can_go_back, can_go_forward) = saved.history.bounds();
                    Lookup::Hibernated(Box::new(BrowserNavigation {
                        tab_id: tab_id.clone(),
                        url: saved.url.clone().unwrap_or_default(),
                        title: saved.title.clone(),
                        favicon: saved.favicon.clone(),
                        revision: saved.revision.to_string(),
                        loading: false,
                        can_go_back,
                        can_go_forward,
                        zoom_percent: saved.zoom_percent,
                        device: None,
                        device_unconfirmed: false,
                        error: None,
                        print_unavailable_reason: None,
                        annotate_unavailable_reason: None,
                        device_unavailable_reason: None,
                    }))
                } else {
                    Lookup::Missing
                }
            };
            match lookup {
                Lookup::Live(pair) => break Ok(*pair),
                Lookup::Hibernated(nav) => break Err(*nav),
                Lookup::WaitOpening if wake_waits < super::super::residency::WAKE_WAIT_ATTEMPTS => {
                    wake_waits += 1;
                    tokio::time::sleep(super::super::residency::WAKE_WAIT_INTERVAL).await;
                }
                Lookup::WaitOpening | Lookup::Missing => {
                    return Err("browser tab unavailable".into());
                }
            }
        };
        let (webview, snapshot) = match webview_or_hibernated {
            Ok(live) => live,
            Err(hibernated) => return Ok(hibernated),
        };
        let revision = snapshot.revision;
        let result =
            tauri::async_runtime::spawn_blocking(move || navigation_state(&webview, &snapshot))
                .await
                .map_err(|error| error.to_string())?;
        let unchanged = state
            .tabs
            .lock()
            .map_err(|error| error.to_string())?
            .snapshot(&tab_id)
            .is_some_and(|current| current.revision == revision);
        if unchanged {
            return result;
        }
        if attempt == 2 {
            return Err("browser navigation changed; retry status".into());
        }
    }
    Err("browser navigation changed; retry status".into())
}

pub(super) fn emit_or_retry(app: AppHandle, webview: Webview) {
    let label = webview.label().to_owned();
    let target = app
        .state::<BrowserState>()
        .tabs
        .lock()
        .ok()
        .and_then(|mut tabs| tabs.take_fallback(&label));
    if let Some(target) = target {
        tauri::async_runtime::spawn(async move {
            let result = admit_url(&target)
                .map_err(str::to_owned)
                .and_then(|url| webview.navigate(url).map_err(|error| error.to_string()));
            if result.is_err() {
                if let Ok(mut tabs) = app.state::<BrowserState>().tabs.lock() {
                    tabs.abort_fallback(&label);
                }
                emit_snapshot(app, webview);
            }
        });
    } else {
        emit_snapshot(app, webview);
    }
}
