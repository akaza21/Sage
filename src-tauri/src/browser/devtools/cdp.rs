use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    time::Duration,
};

use super::developer_session::Session;
use tauri::{Manager, Webview};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_11, ICoreWebView2CallDevToolsProtocolMethodCompletedHandler,
};
use windows_core::{Interface, PCWSTR};

#[derive(Default)]
pub(super) struct Dispatch {
    pub issued: Option<Arc<AtomicBool>>,
    pub session: Option<Arc<Session>>,
    pub raw_session_id: Option<String>,
}

use sage_browser::BrowserFailure;
use sage_browser::permission::BrowserDispatchPermit;

use super::super::BrowserState;

mod response;

const QUEUED: u8 = 0;
const ISSUED: u8 = 1;
const CANCELLED: u8 = 2;

#[derive(Clone)]
struct IssueAttempt(Arc<AtomicU8>);

impl IssueAttempt {
    fn new() -> Self {
        Self(Arc::new(AtomicU8::new(QUEUED)))
    }
    fn issue<T>(
        &self,
        issued_marker: Option<&AtomicBool>,
        issue: impl FnOnce() -> Result<T, BrowserFailure>,
    ) -> Result<T, BrowserFailure> {
        self.0
            .compare_exchange(QUEUED, ISSUED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BrowserFailure::Unavailable)?;
        if let Some(marker) = issued_marker {
            marker.store(true, Ordering::Release);
        }
        issue()
    }
    fn timeout(&self) -> BrowserFailure {
        match self
            .0
            .compare_exchange(QUEUED, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) | Err(CANCELLED) => BrowserFailure::Unavailable,
            Err(_) => BrowserFailure::OutcomeUnknown,
        }
    }
    fn disconnected_failure(&self) -> BrowserFailure {
        self.timeout()
    }
}

pub(in crate::browser) fn call(
    webview: &Webview,
    method: &str,
    params: &str,
    max_result_bytes: usize,
    timeout: Duration,
) -> Result<String, BrowserFailure> {
    call_with_permit(
        webview,
        method,
        params,
        max_result_bytes,
        timeout,
        None,
        Dispatch::default(),
    )
}

pub(in crate::browser) fn call_session(
    webview: &Webview,
    session_id: Option<&str>,
    method: &str,
    params: &str,
    max_result_bytes: usize,
    timeout: Duration,
) -> Result<String, BrowserFailure> {
    let raw_session_id = session_id.filter(|id| !id.is_empty()).map(str::to_owned);
    call_with_permit(
        webview,
        method,
        params,
        max_result_bytes,
        timeout,
        None,
        Dispatch {
            issued: None,
            session: None,
            raw_session_id,
        },
    )
}

pub(super) fn call_with_permit(
    webview: &Webview,
    method: &str,
    params: &str,
    max_result_bytes: usize,
    timeout: Duration,
    permit: Option<BrowserDispatchPermit>,
    dispatch: Dispatch,
) -> Result<String, BrowserFailure> {
    sage_browser::devtools::transport::admit_request(method, params)?;
    // Keep successful by-reference evaluation and serializer state handles
    // until the complete serialization finishes.
    // Failed and late completions release even if the caller stopped waiting.
    let release_on_completion = sage_browser::developer::releases_on_completion(method, params);
    let defer_release = matches!(method, "Runtime.evaluate" | "Runtime.callFunctionOn")
        && serde_json::from_str::<serde_json::Value>(params)
            .is_ok_and(|params| params["returnByValue"] == false);
    let capture_clip = if dispatch.session.is_some() && method == "Page.captureScreenshot" {
        let params = serde_json::from_str(params).map_err(|_| BrowserFailure::InvalidRequest)?;
        Some(
            sage_browser::developer::ScreenshotCapture::parse(&params)?
                .clip
                .ok_or(BrowserFailure::InvalidRequest)?,
        )
    } else {
        None
    };
    let method = wide(method);
    let params = wide(params);
    let attempt = IssueAttempt::new();
    let callback_attempt = attempt.clone();
    let timeout_permit = permit.clone();
    let scoped_session = dispatch.session.clone();
    let app = webview.app_handle().clone();
    let tab_id = webview.label().to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |platform| {
            let result = (|| {
                // SAFETY: `with_webview` executes on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|_| BrowserFailure::Unavailable)?;
                let completed_sender = sender.clone();
                let release_core =
                    (release_on_completion && dispatch.session.is_none()).then(|| core.clone());
                let release_session = dispatch.session.as_ref().map(Arc::downgrade);
                let completion = dispatch
                    .session
                    .as_ref()
                    .map(Session::begin_completion)
                    .transpose()?;
                let completed = response::handler(
                    max_result_bytes,
                    Box::new(move |result| {
                        let release = || {
                            if let Some(session) =
                                release_session.as_ref().and_then(std::sync::Weak::upgrade)
                            {
                                session.release_objects();
                            }
                            if let Some(core) = &release_core {
                                release_developer_objects(core);
                            }
                        };
                        if release_on_completion && (!defer_release || result.is_err()) {
                            release();
                        }
                        if let Some(mut completion) = completion {
                            completion.acknowledge();
                        }
                        if completed_sender.try_send(result).is_err()
                            && release_on_completion
                            && defer_release
                        {
                            release();
                        }
                        Ok(())
                    }),
                );
                let issue = || {
                    if let Some(session) = &dispatch.session {
                        return session.with_id(|id| {
                            let session = wide(id);
                            // SAFETY: `core` is live on the UI STA thread; UTF-16 buffers are NUL-terminated and live for the call.
                            unsafe {
                                core.cast::<ICoreWebView2_11>().and_then(|core| {
                                    core.CallDevToolsProtocolMethodForSession(
                                        PCWSTR(session.as_ptr()),
                                        PCWSTR(method.as_ptr()),
                                        PCWSTR(params.as_ptr()),
                                        &completed,
                                    )
                                })
                            }
                            .map_err(|_| BrowserFailure::Unavailable)
                        });
                    }
                    if let Some(session_id) = &dispatch.raw_session_id {
                        let session = wide(session_id);
                        // SAFETY: `core` is live on the UI STA thread; UTF-16 buffers are NUL-terminated and live for the call.
                        return unsafe {
                            core.cast::<ICoreWebView2_11>().and_then(|core| {
                                core.CallDevToolsProtocolMethodForSession(
                                    PCWSTR(session.as_ptr()),
                                    PCWSTR(method.as_ptr()),
                                    PCWSTR(params.as_ptr()),
                                    &completed,
                                )
                            })
                        }
                        .map_err(|_| BrowserFailure::Unavailable);
                    }
                    // SAFETY: `core` is live on the UI STA thread; UTF-16 buffers are NUL-terminated and live for the call.
                    unsafe {
                        core.CallDevToolsProtocolMethod(
                            PCWSTR(method.as_ptr()),
                            PCWSTR(params.as_ptr()),
                            &completed,
                        )
                    }
                    .map_err(|_| BrowserFailure::Unavailable)
                };
                let issue_marked = || {
                    callback_attempt.issue(dispatch.issued.as_deref(), || {
                        if let Some(permit) = &permit {
                            permit.mark_issued();
                        }
                        issue()
                    })
                };
                let issue_admitted = || match capture_clip {
                    Some(clip) => {
                        super::native::capture_scale::with_scale(&platform.controller(), |scale| {
                            clip.admit(scale)?;
                            issue_marked()
                        })
                    }
                    None => issue_marked(),
                };
                match permit.as_ref() {
                    Some(permit) => permit.with_live_lock(|| {
                        app.state::<BrowserState>()
                            .mark_agent_download_provenance(&tab_id);
                        issue_admitted()
                    }),
                    None => issue_admitted(),
                }
            })();
            if let Err(error) = result {
                let _ = sender.try_send(Err(error));
            }
        })
        .map_err(|_| BrowserFailure::Unavailable)?;
    let deadline = std::time::Instant::now() + timeout;
    let result = loop {
        if timeout_permit
            .as_ref()
            .is_some_and(|permit| !permit.is_live() && !permit.was_invalidated_by_navigation())
        {
            attempt.timeout();
            if let Some(session) = &scoped_session {
                session.close(true);
            }
            return Err(timeout_permit.as_ref().unwrap().revoked_failure());
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            let error = attempt.timeout();
            if let Some(session) = &scoped_session {
                session.close(true);
            } else if error == BrowserFailure::OutcomeUnknown
                && let Some(permit) = timeout_permit
            {
                permit.revoke();
            }
            return Err(error);
        }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(result) => break result?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(session) = &scoped_session {
                    session.close(true);
                }
                return Err(attempt.disconnected_failure());
            }
        }
    };
    if result.len() > max_result_bytes {
        return Err(BrowserFailure::Capacity);
    }
    Ok(result)
}

/// Fire-and-forget `Runtime.releaseObjectGroup` on developer mode's group,
/// from the UI thread, outside any permit.
pub(super) fn release_developer_objects(
    core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
) {
    notify(
        core,
        "Runtime.releaseObjectGroup",
        &sage_browser::developer::release_params(),
    );
}

pub(super) fn notify(
    core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    method: &str,
    params: &str,
) {
    let method = wide(method);
    let params = wide(params);
    // SAFETY: `core` is live on the UI STA thread; `method` and `params` are NUL-terminated UTF-16 buffers.
    let _ = unsafe {
        core.CallDevToolsProtocolMethod(
            PCWSTR(method.as_ptr()),
            PCWSTR(params.as_ptr()),
            None::<&ICoreWebView2CallDevToolsProtocolMethodCompletedHandler>,
        )
    };
}

pub(super) fn notify_session(
    core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    session: &str,
    method: &str,
    params: &str,
) {
    if session.is_empty() {
        return;
    }
    let session = wide(session);
    let method = wide(method);
    let params = wide(params);
    if let Ok(core) = core.cast::<ICoreWebView2_11>() {
        // SAFETY: `core` is live on the UI STA thread; UTF-16 buffers are NUL-terminated and live for the call.
        let _ = unsafe {
            core.CallDevToolsProtocolMethodForSession(
                PCWSTR(session.as_ptr()),
                PCWSTR(method.as_ptr()),
                PCWSTR(params.as_ptr()),
                None::<&ICoreWebView2CallDevToolsProtocolMethodCompletedHandler>,
            )
        };
    }
}

pub(super) fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
#[path = "cdp/tests.rs"]
mod tests;
