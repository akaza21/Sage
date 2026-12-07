use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

use tauri::{AppHandle, Emitter, Manager, Webview};
use webview2_com::{
    BytesReceivedChangedEventHandler, CoTaskMemPWSTR, DownloadStartingEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_DOWNLOAD_STATE, COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED,
        COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, ICoreWebView2_4, ICoreWebView2Deferral,
        ICoreWebView2DownloadOperation, ICoreWebView2DownloadStartingEventArgs,
    },
    StateChangedEventHandler,
};
use windows_core::{HSTRING, Interface, PWSTR};

use super::BrowserState;
use sage_browser::downloads::{DownloadView, reservation::Reservation};

mod ask;
mod choice;
mod planning;
mod settlement;
mod watchdog;

struct PendingDownload {
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    operation: ICoreWebView2DownloadOperation,
    timer_id: usize,
    armed_at: Instant,
    app: AppHandle,
    tab_id: String,
    /// Save the chosen folder once the download starts, if the stored folder
    /// is still at this revision.
    remember: Option<i64>,
}

thread_local! {
    // WebView2 interfaces are apartment-bound and must never enter BrowserState.
    static PENDING: RefCell<BTreeMap<u64, PendingDownload>> = const { RefCell::new(BTreeMap::new()) };
    static ACTIVE: RefCell<BTreeMap<u64, ICoreWebView2DownloadOperation>> = const { RefCell::new(BTreeMap::new()) };
    static RESERVED: RefCell<BTreeMap<u64, Reservation>> = const { RefCell::new(BTreeMap::new()) };
}

fn emit_views(app: &AppHandle, tab_id: &str) {
    let views: Option<Vec<DownloadView>> = app
        .state::<BrowserState>()
        .downloads
        .lock()
        .ok()
        .map(|registry| registry.views(tab_id));
    if let Some(downloads) = views {
        let _ = app.emit_to(
            "main",
            "browser:downloads",
            serde_json::json!({
                "tabId": tab_id,
                "downloads": downloads,
            }),
        );
    }
}

pub(crate) async fn register_native(app: AppHandle, webview: Webview) -> Result<(), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let tab_id = webview.label().to_owned();
    let callback_webview = webview.clone();
    webview
        .with_webview(move |platform| {
            let result: Result<(), String> = (|| {
                // SAFETY: `with_webview` executes on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|error| error.to_string())?;
                let core: ICoreWebView2_4 = core.cast().map_err(|error| error.to_string())?;
                let mut token = 0;
                // SAFETY: `core` is a live `ICoreWebView2_4` on the UI STA thread and `&mut token` receives the registration token.
                unsafe {
                    core.add_DownloadStarting(
                        &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                            if let Some(args) = args {
                                start_download(&app, &callback_webview, &tab_id, args)?;
                            }
                            Ok(())
                        })),
                        &mut token,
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

fn start_download(
    app: &AppHandle,
    webview: &Webview,
    tab_id: &str,
    args: ICoreWebView2DownloadStartingEventArgs,
) -> windows_core::Result<()> {
    let prepared = (|| {
        // SAFETY: `args` is a live COM event-args object on the WebView2 UI STA thread.
        let operation = unsafe { args.DownloadOperation()? };
        let mut source = PWSTR::null();
        // SAFETY: `operation` is a live COM interface on the UI STA thread; `CoTaskMemPWSTR` frees `source`.
        unsafe { operation.Uri(&mut source)? };
        let source = CoTaskMemPWSTR::from(source).to_string();
        let mut suggested = PWSTR::null();
        // SAFETY: `args` is live on the UI STA thread; `CoTaskMemPWSTR` frees `suggested`.
        unsafe { args.ResultFilePath(&mut suggested)? };
        let mut mime = PWSTR::null();
        // SAFETY: `operation` is live on the UI STA thread; `CoTaskMemPWSTR` frees `mime` on Ok.
        let mime = unsafe { operation.MimeType(&mut mime) }
            .ok()
            .map(|()| CoTaskMemPWSTR::from(mime).to_string())
            .filter(|mime| !mime.is_empty());
        Ok::<_, windows_core::Error>((
            operation,
            source,
            CoTaskMemPWSTR::from(suggested).to_string(),
            mime,
        ))
    })();
    let (operation, source, suggested, mime) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // SAFETY: `args` is live on the UI STA thread during the `DownloadStarting` callback.
            unsafe {
                let _ = args.SetCancel(true);
                let _ = args.SetHandled(true);
            }
            return Err(error);
        }
    };
    // Diagnostic trace only: a navigation that became a download commits
    // nothing, so it settles as abandoned (`navigation::outcome`).
    if let Ok(mut tabs) = app.state::<BrowserState>().tabs.lock() {
        tabs.note_download(tab_id);
    }
    let file_name = Path::new(&suggested)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download")
        .to_owned();
    let id = app
        .state::<BrowserState>()
        .downloads
        .lock()
        .ok()
        .and_then(|mut registry| registry.begin(tab_id, &source, &file_name).ok());
    let Some(id) = id else {
        // SAFETY: `args` is live on the UI STA thread during the `DownloadStarting` callback.
        unsafe {
            args.SetCancel(true)?;
            args.SetHandled(true)?;
        }
        return Ok(());
    };
    // SAFETY: `args` is live on the UI STA thread and the returned deferral is stored in thread-local `PENDING`.
    let deferral = match unsafe { args.GetDeferral() } {
        Ok(deferral) => deferral,
        Err(error) => {
            if let Ok(mut registry) = app.state::<BrowserState>().downloads.lock() {
                registry.settle(id, "error");
            }
            // SAFETY: `args` is live on the UI STA thread during the `DownloadStarting` callback.
            unsafe {
                args.SetCancel(true)?;
                args.SetHandled(true)?;
            }
            emit_views(app, tab_id);
            return Err(error);
        }
    };
    let Some((timer_id, armed_at)) = watchdog::arm() else {
        if let Ok(mut registry) = app.state::<BrowserState>().downloads.lock() {
            registry.settle(id, "error");
        }
        // SAFETY: `args`, `operation`, and `deferral` are live COM interfaces on the UI STA thread; `deferral` is completed once here.
        unsafe {
            let _ = args.SetCancel(true);
            let _ = operation.Cancel();
            let _ = deferral.Complete();
        }
        emit_views(app, tab_id);
        return Err(windows_core::Error::from_win32());
    };
    PENDING.with_borrow_mut(|pending| {
        pending.insert(
            id,
            PendingDownload {
                args,
                deferral,
                operation,
                timer_id,
                armed_at,
                app: app.clone(),
                tab_id: tab_id.to_owned(),
                remember: None,
            },
        );
    });
    emit_views(app, tab_id);

    // Folder checks and the name reservation touch the file system, which
    // can block (an offline network share), so they run off this thread.
    ask::plan_off_thread(app, webview, tab_id, id, file_name, mime);
    Ok(())
}

fn complete_choice(app: &AppHandle, tab_id: &str, id: u64, path: Option<std::path::PathBuf>) {
    let pending = PENDING.with_borrow_mut(|downloads| downloads.remove(&id));
    if let Some(pending) = pending {
        watchdog::disarm(pending.timer_id);
        let selected =
            path.and_then(|path| path.to_str().map(|text| (path.clone(), text.to_owned())));
        if let Some((path, path_text)) = selected {
            let allowed = app
                .state::<BrowserState>()
                .downloads
                .lock()
                .is_ok_and(|mut registry| {
                    choice::accept_destination(
                        &mut registry,
                        id,
                        RESERVED
                            .with_borrow(|reserved| {
                                reserved
                                    .get(&id)
                                    .map(|reservation| reservation.path().to_owned())
                            })
                            .unwrap_or(path),
                        pending.armed_at,
                        Instant::now(),
                    )
                });
            if allowed {
                // SAFETY: `pending.args` is live on the UI STA thread before deferral completion and the `HSTRING` lives for the call.
                let configured = unsafe {
                    pending
                        .args
                        .SetResultFilePath(&HSTRING::from(path_text.as_str()))
                        .and_then(|()| pending.args.SetHandled(true))
                }
                .is_ok();
                if configured {
                    if install_progress(app.clone(), tab_id.to_owned(), id, &pending.operation)
                        .is_ok()
                    {
                        if let Some(revision) = pending.remember {
                            choice::remember_choice(app, revision, Path::new(&path_text));
                        }
                        ACTIVE.with_borrow_mut(|active| {
                            active.insert(id, pending.operation);
                        });
                    } else {
                        if let Ok(mut registry) = app.state::<BrowserState>().downloads.lock() {
                            registry.settle(id, "error");
                        }
                        // SAFETY: `pending.args` and `pending.operation` are live on the UI STA thread before deferral completion.
                        unsafe {
                            let _ = pending.args.SetCancel(true);
                            let _ = pending.operation.Cancel();
                        }
                    }
                } else {
                    if let Ok(mut registry) = app.state::<BrowserState>().downloads.lock() {
                        registry.settle(id, "error");
                    }
                    // SAFETY: `pending.args` is live on the UI STA thread before deferral completion.
                    let _ = unsafe { pending.args.SetCancel(true) };
                }
            } else {
                // SAFETY: `pending.args` is live on the UI STA thread before deferral completion.
                let _ = unsafe { pending.args.SetCancel(true) };
            }
        } else {
            let _ = app
                .state::<BrowserState>()
                .downloads
                .lock()
                .map(|mut registry| {
                    registry.settle(id, "canceled");
                });
            // SAFETY: `pending.args` is live on the UI STA thread before deferral completion.
            let _ = unsafe { pending.args.SetCancel(true) };
        }
        // SAFETY: `pending` was removed from thread-local `PENDING`, so its deferral is completed once on the UI STA thread.
        let _ = unsafe { pending.deferral.Complete() };
    }
    if !ACTIVE.with_borrow(|active| active.contains_key(&id)) {
        release_reserved(id);
    }
    emit_views(app, tab_id);
}

fn release_reserved(id: u64) {
    RESERVED.with_borrow_mut(|reserved| reserved.remove(&id));
}

fn install_progress(
    app: AppHandle,
    tab_id: String,
    id: u64,
    operation: &ICoreWebView2DownloadOperation,
) -> windows_core::Result<()> {
    let progress_app = app.clone();
    let progress_tab = tab_id.clone();
    let mut token = 0;
    // SAFETY: `operation` is a live COM download interface on the UI STA thread; all COM queries inside the handler run on the UI STA thread with valid out-parameters.
    unsafe {
        operation.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(sender) = sender {
                    let mut received = 0;
                    let mut total = 0;
                    sender.BytesReceived(&mut received)?;
                    sender.TotalBytesToReceive(&mut total)?;
                    if let Ok(mut registry) = progress_app.state::<BrowserState>().downloads.lock()
                    {
                        registry.progress(
                            id,
                            received.max(0) as u64,
                            (total >= 0).then_some(total as u64),
                        );
                    }
                    emit_views(&progress_app, &progress_tab);
                }
                Ok(())
            })),
            &mut token,
        )
    }?;
    let mut token = 0;
    // SAFETY: `operation` is a live COM download interface on the UI STA thread; `State` and `ResultFilePath` run on the UI STA thread and `CoTaskMemPWSTR` frees `raw`.
    unsafe {
        operation.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(sender) = sender {
                    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                    sender.State(&mut state)?;
                    if state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                        let terminal = if state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
                            "completed"
                        } else {
                            "interrupted"
                        };
                        let mut raw = PWSTR::null();
                        let saved = sender
                            .ResultFilePath(&mut raw)
                            .ok()
                            .map(|()| CoTaskMemPWSTR::from(raw).to_string());
                        let saved = saved.filter(|saved| !saved.is_empty());
                        settlement::finish(
                            &app,
                            &tab_id,
                            id,
                            terminal,
                            saved.map(std::path::PathBuf::from),
                        );
                    }
                }
                Ok(())
            })),
            &mut token,
        )
    }?;
    Ok(())
}

pub(crate) fn cancel_native(webview: &Webview, ids: Vec<u64>) -> Result<(), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |_| {
            let mut result = Ok(());
            for id in ids {
                if let Some(pending) = PENDING.with_borrow_mut(|entries| entries.remove(&id)) {
                    watchdog::disarm(pending.timer_id);
                    // SAFETY: `pending` was removed from `PENDING` on the UI STA thread; its COM interfaces are live and the deferral is completed once.
                    let (canceled, completed) = unsafe {
                        (
                            pending.args.SetCancel(true).is_ok()
                                || pending.operation.Cancel().is_ok(),
                            pending.deferral.Complete().is_ok(),
                        )
                    };
                    if !canceled || !completed {
                        result = Err("browser download cancellation failed".into());
                    }
                } else if let Some(operation) =
                    ACTIVE.with_borrow(|entries| entries.get(&id).cloned())
                {
                    // Completed silent downloads stay tracked while publication
                    // waits on the worker. The registry cancellation below is
                    // enough to prevent that queued publication from running.
                    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                    // SAFETY: `operation` is a live apartment-bound COM interface in `ACTIVE` on the UI STA thread.
                    let failed = unsafe {
                        operation.State(&mut state).is_err()
                            || (state != COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
                                && operation.Cancel().is_err())
                    };
                    if failed {
                        result = Err("browser download cancellation failed".into());
                    }
                } else {
                    result = Err("browser download unavailable".into());
                }
            }
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| error.to_string())?
}
