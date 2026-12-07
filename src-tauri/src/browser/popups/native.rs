//! All policy lives in `opener.rs`; this file only moves WebView2 objects and
//! checks every HRESULT, and the deferral ordering is the Linux-tested
//! `settle.rs`.
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, Instant},
};

use tauri::{AppHandle, Manager, Webview};
use url::Url;
use webview2_com::{
    CoTaskMemPWSTR,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_2, ICoreWebView2Deferral,
        ICoreWebView2NewWindowRequestedEventArgs,
    },
    NewWindowRequestedEventHandler, WindowCloseRequestedEventHandler,
};
use windows_core::{Interface, PWSTR};

use super::super::{BrowserState, lifecycle};
use super::{INITIAL_BLANK, MAX_PENDING_POPUPS, emit_popup_intent, enqueue_intent};
use sage_browser::popup_settle::{NewWindowRequest, PopupSettleError, Settlement, settle};

struct PendingPopup {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    environment: lifecycle::TabEnvironment,
    opener: String,
    requested: String,
    url: String,
}

thread_local! {
    // WebView2 interfaces are apartment-bound and must never enter
    // BrowserState. Bounded by MAX_PENDING_POPUPS (checked before insert).
    static PENDING: RefCell<BTreeMap<u64, PendingPopup>> = const { RefCell::new(BTreeMap::new()) };
}

pub(crate) async fn register_native(app: AppHandle, webview: Webview) -> Result<(), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let opener = webview.label().to_owned();
    webview
        .with_webview(move |platform| {
            let result = (|| {
                // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|error| error.to_string())?;
                let mut token = 0;
                let close_app = app.clone();
                let close_label = opener.clone();
                // SAFETY: `core` is a live COM interface on the UI STA thread and `&mut token` receives the event token.
                unsafe {
                    core.add_NewWindowRequested(
                        &NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                            if let Some(args) = args {
                                request(&app, &opener, sender, args);
                            }
                            Ok(())
                        })),
                        &mut token,
                    )
                }
                .map_err(|error| error.to_string())?;
                let mut close_token = 0;
                // SAFETY: `core` is a live COM interface on the UI STA thread and `&mut close_token` receives the event token.
                unsafe {
                    core.add_WindowCloseRequested(
                        &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                            let app = close_app.clone();
                            let tab_id = close_label.clone();
                            tauri::async_runtime::spawn(async move {
                                let state = app.state::<BrowserState>();
                                let _ = lifecycle::close_browser_tab(&app, &state, tab_id).await;
                            });
                            Ok(())
                        })),
                        &mut close_token,
                    )
                }
                .map_err(|error| error.to_string())
            })();
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| error.to_string())?
}

/// Runs inside the WebView2 callback; creating a WebView2 here would re-enter,
/// so the tab creation is posted to the event loop.
fn request(
    app: &AppHandle,
    opener: &str,
    sender: Option<ICoreWebView2>,
    args: ICoreWebView2NewWindowRequestedEventArgs,
) {
    let mut uri = PWSTR::null();
    // SAFETY: `args` is a live COM event-args interface on the UI STA thread; `CoTaskMemPWSTR` frees `uri` on Ok.
    if let Err(error) = unsafe { args.Uri(&mut uri) } {
        return deny_and_enqueue(app, &args, opener, "", &format!("Uri failed: {error}"));
    }
    let requested = CoTaskMemPWSTR::from(uri).to_string();
    let state = app.state::<BrowserState>();
    let reserved = match (state.tabs.lock(), state.popups.lock()) {
        (Ok(tabs), Ok(mut popups)) => popups.reserve_native(&tabs, opener, &requested),
        _ => None,
    };
    let Some(intent) = reserved else {
        return deny_and_enqueue(app, &args, opener, &requested, "not admitted");
    };
    let prepared = (|| -> Result<_, String> {
        if PENDING.with_borrow(|pending| pending.len() >= MAX_PENDING_POPUPS) {
            return Err("too many deferred popups".into());
        }
        let core: ICoreWebView2_2 = sender
            .ok_or("opener WebView2 unavailable")?
            .cast()
            .map_err(|error| error.to_string())?;
        // SAFETY: `core` is a live `ICoreWebView2_2` COM interface on the UI STA thread.
        let environment = unsafe { core.Environment() }.map_err(|error| error.to_string())?;
        // SAFETY: `args` is live on the UI STA thread and the returned deferral is stored in thread-local `PENDING`.
        let deferral = unsafe { args.GetDeferral() }.map_err(|error| error.to_string())?;
        Ok((environment, deferral))
    })();
    let (environment, deferral) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            release(app, intent.id, None);
            return deny_and_enqueue(app, &args, opener, &requested, &error);
        }
    };
    let id = intent.id;
    PENDING.with_borrow_mut(|pending| {
        pending.insert(
            id,
            PendingPopup {
                args,
                deferral,
                environment,
                opener: opener.to_owned(),
                requested,
                url: intent.url,
            },
        );
    });
    let dispatch_app = app.clone();
    // Off the main thread `run_on_main_thread` posts to the event loop
    // instead of running inline (tauri-runtime-wry-2.11.4/src/lib.rs:235-254).
    tauri::async_runtime::spawn(async move {
        let attach_app = dispatch_app.clone();
        if let Err(error) = dispatch_app.run_on_main_thread(move || attach(&attach_app, id)) {
            // The event loop is gone, so the apartment-bound deferral cannot be
            // completed from here; release the bounded reservation at least.
            release(&dispatch_app, id, None);
            tracing::warn!("browser popup dispatch failed; WebView2 deferral left open: {error}");
        }
    });
}

/// Main thread only. `settle` calls SetNewWindow/SetHandled and completes the
/// deferral exactly once.
fn attach(app: &AppHandle, id: u64) {
    let Some((opener, requested, loading, environment)) = PENDING.with_borrow(|pending| {
        pending.get(&id).map(|popup| {
            (
                popup.opener.clone(),
                popup.requested.clone(),
                popup.url != INITIAL_BLANK,
                popup.environment.clone(),
            )
        })
    }) else {
        return;
    };
    let state = app.state::<BrowserState>();
    let created = lifecycle::open_popup_tab(app, &state, environment, loading);
    let label = created.as_ref().ok().cloned();
    let prepared = created.and_then(|label| prepare(app, &state, id, &opener, &label));
    let mut request = NativeRequest {
        id,
        webview: label
            .as_deref()
            .and_then(|label| state.webview_for_tab(label)),
    };
    match settle(&mut request, prepared) {
        Settlement::Attached => {
            emit_popup_intent(app, id);
            super::cleanup::expire_unacknowledged(app);
        }
        Settlement::FallBack(reason) => {
            // Queue only after the child's close, so it does not hold the
            // tab-cap slot the opener-less fallback needs.
            release_then(app, id, label, move |app| {
                fall_back(app, &opener, &requested, &reason)
            });
        }
        Settlement::Abandoned(reason) => {
            // WebView2 may already host the popup: close it, never duplicate it.
            release(app, id, label);
            tracing::warn!("browser popup closed without fallback: {reason}");
        }
    }
}

fn prepare(
    app: &AppHandle,
    state: &BrowserState,
    id: u64,
    opener: &str,
    label: &str,
) -> Result<(), String> {
    let webview = state
        .webview_for_tab(label)
        .ok_or("popup tab unavailable")?;
    webview
        .hide()
        .map_err(|error| format!("popup tab hide failed: {error}"))?;
    let linked = match (state.tabs.lock(), state.popups.lock()) {
        (Ok(tabs), Ok(mut popups)) => {
            tabs.entries.contains_key(opener) && popups.native_opened(id, label, Instant::now())
        }
        _ => false,
    };
    if !linked {
        return Err("popup opener closed during open".into());
    }
    state
        .downloads
        .lock()
        .map_err(|error| error.to_string())?
        .set_provenance(label, sage_browser::downloads::NavigationProvenance::User);
    // Hooks go on before SetNewWindow so that SetNewWindow stays the last
    // step that can still fall back without a duplicate tab. `with_webview`
    // runs inline on the main thread, so `block_on` cannot wait on itself.
    tauri::async_runtime::block_on(lifecycle::register_tab_hooks(app, &webview))
}

/// The real WebView2 request; `complete` removes it, so it runs at most once.
struct NativeRequest {
    id: u64,
    webview: Option<Webview>,
}

fn pending_args(id: u64) -> Result<ICoreWebView2NewWindowRequestedEventArgs, String> {
    PENDING
        .with_borrow(|pending| pending.get(&id).map(|popup| popup.args.clone()))
        .ok_or_else(|| "popup request expired".to_owned())
}

fn popup_err(error: impl std::fmt::Display) -> PopupSettleError {
    PopupSettleError(error.to_string())
}

impl NewWindowRequest for NativeRequest {
    fn set_new_window(&mut self) -> Result<(), PopupSettleError> {
        let webview = self
            .webview
            .as_ref()
            .ok_or_else(|| popup_err("popup tab unavailable"))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let id = self.id;
        webview
            .with_webview(move |platform| {
                let result = (|| {
                    // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
                    let core = unsafe { platform.controller().CoreWebView2() }
                        .map_err(|e| popup_err(format!("CoreWebView2 failed: {e}")))?;
                    let args = pending_args(id).map_err(PopupSettleError)?;
                    // SAFETY: `args` and `core` are live apartment-bound COM interfaces on the same UI STA thread before deferral completion.
                    unsafe { args.SetNewWindow(&core) }
                        .map_err(|e| popup_err(format!("SetNewWindow failed: {e}")))
                })();
                let _ = sender.send(result);
            })
            .map_err(popup_err)?;
        receiver
            .try_recv()
            .map_err(|_| popup_err("popup attach did not run on the main thread"))?
    }

    fn set_handled(&mut self) -> Result<(), PopupSettleError> {
        let args = pending_args(self.id).map_err(PopupSettleError)?;
        // SAFETY: `args` is live in thread-local `PENDING` on the UI STA thread before deferral completion.
        unsafe { args.SetHandled(true) }.map_err(popup_err)
    }

    fn complete(&mut self) -> Result<(), PopupSettleError> {
        let popup = PENDING
            .with_borrow_mut(|pending| pending.remove(&self.id))
            .ok_or_else(|| popup_err("deferral already completed"))?;
        // SAFETY: `popup` was removed from thread-local `PENDING`, so its deferral is completed once on the UI STA thread.
        unsafe { popup.deferral.Complete() }.map_err(popup_err)
    }
}

fn release(app: &AppHandle, id: u64, label: Option<String>) {
    release_then(app, id, label, |_| {});
}

/// Retains cleanup ownership until close succeeds, then runs `after`.
fn release_then(
    app: &AppHandle,
    id: u64,
    label: Option<String>,
    after: impl FnOnce(&AppHandle) + Send + 'static,
) {
    let state = app.state::<BrowserState>();
    if label.is_none()
        && let Ok(mut popups) = state.popups.lock()
    {
        popups.native_failed(id);
    }
    let Some(label) = label else {
        return after(app);
    };
    let close_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = close_app.state::<BrowserState>();
        if let Err(error) = super::cleanup::close_popup(&close_app, &state, id, &label).await {
            tracing::warn!("browser popup cleanup close failed: {error}");
            return;
        }
        after(&close_app);
    });
}

/// Before any deferral: deny the popup synchronously and fall back.
fn deny_and_enqueue(
    app: &AppHandle,
    args: &ICoreWebView2NewWindowRequestedEventArgs,
    opener: &str,
    requested: &str,
    reason: &str,
) {
    // SAFETY: `args` is live on the UI STA thread during the `NewWindowRequested` callback.
    if let Err(error) = unsafe { args.SetHandled(true) } {
        tracing::warn!("browser popup SetHandled failed: {error}");
    }
    fall_back(app, opener, requested, reason);
}

fn fall_back(app: &AppHandle, opener: &str, requested: &str, reason: &str) {
    let queued = Url::parse(requested).is_ok_and(|url| enqueue_intent(app, opener, &url));
    let outcome = if queued {
        "queued without opener"
    } else {
        "denied"
    };
    tracing::warn!("browser popup {outcome}: {reason}");
}
