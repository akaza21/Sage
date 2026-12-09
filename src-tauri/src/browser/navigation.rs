#[cfg(windows)]
use std::{sync::mpsc, time::Duration};

#[cfg(windows)]
use tauri::Manager;
use tauri::{AppHandle, State, Webview};
#[cfg(windows)]
use windows_core::BOOL;

use super::BrowserState;
use sage_core::browser_url::admit_url;

#[cfg(windows)]
mod commit;
pub(crate) mod control;
mod emit;
#[cfg(windows)]
mod favicon;
#[cfg(windows)]
use sage_browser::{
    NavigationCompletion, NavigationSettled, WEB_ERROR_OPERATION_CANCELED, WEB_ERROR_UNKNOWN,
};
mod start;
mod status;
mod tabs;
#[cfg(windows)]
mod title;
use emit::emit_snapshot;
pub(super) use emit::navigation_state;
pub(crate) use status::BrowserNavigation;
#[cfg(windows)]
use status::emit_or_retry;

#[tauri::command]
pub(crate) async fn browser_status(
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<BrowserNavigation, String> {
    status::browser_status(state, tab_id).await
}

#[cfg(windows)]
pub(crate) async fn register_native(app: AppHandle, webview: Webview) -> Result<(), String> {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
            COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
        },
        NavigationCompletedEventHandler, NavigationStartingEventHandler, SourceChangedEventHandler,
    };
    use windows_core::PWSTR;

    const _: () = assert!(
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED.0 == WEB_ERROR_OPERATION_CANCELED
            && COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN.0 == WEB_ERROR_UNKNOWN
    );

    use super::popups::{INITIAL_BLANK, navigation_admitted};

    let label = webview.label().to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    let event_webview = webview.clone();
    webview
        .with_webview(move |platform| {
            let result: Result<(), String> = (|| {
                // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|error| error.to_string())?;
                let start_app = app.clone();
                let start_label = label.clone();
                let start_webview = event_webview.clone();
                let starting =
                    NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
                        if let Some(args) = args {
                            let mut id = 0;
                            let mut uri = PWSTR::null();
                            // SAFETY: `args` is a live COM event-args object on the UI STA thread; `CoTaskMemPWSTR` frees `uri`.
                            unsafe {
                                args.NavigationId(&mut id)?;
                                args.Uri(&mut uri)?;
                            }
                            let uri = webview2_com::CoTaskMemPWSTR::from(uri).to_string();
                            if !navigation_admitted(&start_app, &start_label, &uri) {
                                // SAFETY: `args` is live on the UI STA thread during `NavigationStarting`.
                                unsafe {
                                    args.SetCancel(true)?;
                                }
                                return Ok(());
                            }
                            if uri == INITIAL_BLANK {
                                return Ok(()); // opener-linked initial document; not a page load
                            }
                            let browser = start_app.state::<BrowserState>();
                            let (started, denied) =
                                match (browser.tabs.lock(), browser.permissions.lock()) {
                                    (Ok(mut tabs), Ok(mut permissions)) => start::begin(
                                        &mut tabs,
                                        &mut permissions,
                                        &start_label,
                                        id,
                                        &uri,
                                    ),
                                    _ => (false, Vec::new()),
                                };
                            super::site_permissions::deny_navigation_native(
                                &start_app,
                                &start_label,
                                denied,
                            );
                            if started {
                                start_app.state::<BrowserState>().user_navigation_started(
                                    &start_label,
                                    id,
                                    &uri,
                                );
                                start_app
                                    .state::<crate::state::AppState>()
                                    .acp
                                    .browser_navigation_started(&start_label);
                                let clear_webview = start_webview.clone();
                                std::thread::spawn(move || {
                                    super::devtools::clear_agent_highlight(&clear_webview);
                                });
                                super::annotate::leave(
                                    &start_app,
                                    &start_label,
                                    super::annotate::Exit::Reveal,
                                );
                                emit_snapshot(start_app.clone(), start_webview.clone());
                            }
                        }
                        Ok(())
                    }));
                let completed_app = app.clone();
                let completed_label = label.clone();
                let completed_webview = event_webview.clone();
                let completed =
                    NavigationCompletedEventHandler::create(Box::new(move |core, args| {
                        if let (Some(core), Some(args)) = (core, args) {
                            let mut id = 0;
                            let mut success = BOOL(0);
                            let mut web_error = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                            let mut source = PWSTR::null();
                            // SAFETY: `core` and `args` are live COM objects on the UI STA thread; `CoTaskMemPWSTR` frees `source`.
                            unsafe {
                                args.NavigationId(&mut id)?;
                                args.IsSuccess(&mut success)?;
                                args.WebErrorStatus(&mut web_error)?;
                                core.Source(&mut source)?;
                            }
                            let source = webview2_com::CoTaskMemPWSTR::from(source).to_string();
                            let completion = NavigationCompletion {
                                success: success.as_bool(),
                                web_error: web_error.0,
                                source: Some(&source),
                            };
                            let settled = completed_app
                                .state::<BrowserState>()
                                .tabs
                                .lock()
                                .ok()
                                .and_then(|mut tabs| {
                                    tabs.settle_navigation(&completed_label, id, completion)
                                });
                            completed_app
                                .state::<BrowserState>()
                                .user_navigation_finished(
                                    &completed_label,
                                    id,
                                    NavigationSettled::own_commit(settled),
                                );
                            if settled.is_some() {
                                let committed_url = completed_app
                                    .state::<BrowserState>()
                                    .tabs
                                    .lock()
                                    .ok()
                                    .and_then(|tabs| {
                                        tabs.entries
                                            .get(&completed_label)
                                            .and_then(|tab| tab.nav.committed_url.clone())
                                    });
                                super::site_permissions::navigation_settled_native(
                                    &completed_app,
                                    &completed_label,
                                    committed_url.as_deref(),
                                );
                                if NavigationSettled::shows_new_document(settled) {
                                    title::capture_completed_title(
                                        &completed_app,
                                        &completed_label,
                                        &source,
                                        &core,
                                    );
                                    favicon::capture_completed(
                                        &completed_app,
                                        &completed_webview,
                                        &completed_label,
                                        &core,
                                    );
                                    super::bounds::schedule_idle_cover_capture(
                                        completed_app.clone(),
                                        completed_label.clone(),
                                        completed_webview.clone(),
                                    );
                                }
                                if let Ok((url, revision)) = completed_app
                                    .state::<BrowserState>()
                                    .settled_tab(&completed_label)
                                {
                                    completed_app
                                        .state::<crate::state::AppState>()
                                        .acp
                                        .browser_navigation_settled(
                                            &completed_label,
                                            &url,
                                            revision,
                                        );
                                }
                                emit_or_retry(completed_app.clone(), completed_webview.clone());
                            }
                        }
                        Ok(())
                    }));
                let source_app = app.clone();
                let source_label = label.clone();
                let source_webview = event_webview.clone();
                let source_changed =
                    SourceChangedEventHandler::create(Box::new(move |core, args| {
                        if let (Some(core), Some(args)) = (core, args) {
                            let mut new_document = BOOL(0);
                            // SAFETY: `args` is a live COM event-args object on the UI STA thread.
                            unsafe {
                                args.IsNewDocument(&mut new_document)?;
                            }
                            if !new_document.as_bool() {
                                let mut source = PWSTR::null();
                                // SAFETY: `core` is a live COM interface on the UI STA thread; `CoTaskMemPWSTR` frees `source`.
                                unsafe {
                                    core.Source(&mut source)?;
                                }
                                let source = webview2_com::CoTaskMemPWSTR::from(source);
                                if source_app.state::<BrowserState>().tabs.lock().is_ok_and(
                                    |mut tabs| {
                                        tabs.source_changed(&source_label, &source.to_string())
                                    },
                                ) {
                                    super::bounds::schedule_idle_cover_capture(
                                        source_app.clone(),
                                        source_label.clone(),
                                        source_webview.clone(),
                                    );
                                    if let Ok((url, revision)) = source_app
                                        .state::<BrowserState>()
                                        .settled_tab(&source_label)
                                    {
                                        source_app
                                            .state::<crate::state::AppState>()
                                            .acp
                                            .browser_navigation_settled(
                                                &source_label,
                                                &url,
                                                revision,
                                            );
                                    }
                                    emit_or_retry(source_app.clone(), source_webview.clone());
                                }
                            }
                        }
                        Ok(())
                    }));
                let (mut start_token, mut complete_token, mut source_token) = (0, 0, 0);
                // SAFETY: `core` is a live COM interface on the UI STA thread and `&mut start_token` receives the token.
                unsafe { core.add_NavigationStarting(&starting, &mut start_token) }
                    .map_err(|error| error.to_string())?;
                let rollback =
                    |complete: Option<i64>, source: Option<i64>, content: Option<i64>| {
                        // SAFETY: Only tokens previously registered on `core` on this UI STA thread are removed.
                        unsafe {
                            if let Some(t) = content {
                                let _ = core.remove_ContentLoading(t);
                            }
                            if let Some(t) = source {
                                let _ = core.remove_SourceChanged(t);
                            }
                            if let Some(t) = complete {
                                let _ = core.remove_NavigationCompleted(t);
                            }
                            let _ = core.remove_NavigationStarting(start_token);
                        }
                    };
                // SAFETY: `core` is live on the UI STA thread and `&mut complete_token` receives the token.
                let completed_reg =
                    unsafe { core.add_NavigationCompleted(&completed, &mut complete_token) };
                if let Err(error) = completed_reg {
                    rollback(None, None, None);
                    return Err(error.to_string());
                }
                // SAFETY: `core` is live on the UI STA thread and `&mut source_token` receives the token.
                let source_reg =
                    unsafe { core.add_SourceChanged(&source_changed, &mut source_token) };
                if let Err(error) = source_reg {
                    rollback(Some(complete_token), None, None);
                    return Err(error.to_string());
                }
                let content_token = match commit::register(app.clone(), label.clone(), &core) {
                    Ok(token) => token,
                    Err(error) => {
                        rollback(Some(complete_token), Some(source_token), None);
                        return Err(error);
                    }
                };
                if let Err(error) =
                    title::register(app.clone(), event_webview.clone(), label.clone(), &core)
                {
                    rollback(
                        Some(complete_token),
                        Some(source_token),
                        Some(content_token),
                    );
                    return Err(error.to_string());
                }
                favicon::register(app.clone(), event_webview.clone(), label.clone(), &core);
                Ok(())
            })();
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(windows))]
pub(crate) async fn register_native(_app: AppHandle, _webview: Webview) -> Result<(), String> {
    Err("native browser navigation is unavailable on this platform".into())
}
