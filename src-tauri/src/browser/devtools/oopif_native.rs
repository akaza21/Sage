//! Bounded WebView2 OOPIF (`<iframe>`) session tracking and one-shot discovery
//! for Browser Annotate.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use tauri::Webview;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    DevToolsProtocolEventReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_11, ICoreWebView2CallDevToolsProtocolMethodCompletedHandler,
        ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
        ICoreWebView2DevToolsProtocolEventReceivedEventArgs2,
        ICoreWebView2DevToolsProtocolEventReceiver,
    },
};
use windows_core::{Interface, PCWSTR, PWSTR};

use sage_browser::BrowserFailure;

use super::cdp;
use sage_browser::devtools::{cdp_port::inspect::inspect_params, transport::OopifSession};

pub(super) const MAX_OOPIF_SESSIONS: usize = 16;
pub(super) const MAX_OOPIF_DEPTH: usize = 4;

pub(super) const AUTO_ATTACH_FILTERED: &str = r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true,"filter":[{"type":"iframe","exclude":false}]}"#;
pub(super) const AUTO_ATTACH_FALLBACK: &str =
    r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true}"#;
pub(super) const AUTO_ATTACH_OFF: &str =
    r#"{"autoAttach":false,"waitForDebuggerOnStart":false,"flatten":true}"#;

static ACTIVE_OOPIFS: LazyLock<Mutex<HashMap<String, Vec<OopifSession>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

type ProbeRegistration = (ICoreWebView2DevToolsProtocolEventReceiver, i64);

thread_local! {
    static PROBE_RECEIVERS: RefCell<HashMap<u64, ProbeRegistration>> = RefCell::new(HashMap::new());
}

pub(super) fn event_session_id(
    args: &ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
) -> Option<String> {
    let args2 = args
        .cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()
        .ok()?;
    let mut raw = PWSTR::null();
    // SAFETY: `args2` is a live COM event-args interface during the callback; `CoTaskMemPWSTR` frees `raw`.
    unsafe { args2.SessionId(&mut raw) }.ok()?;
    let id = CoTaskMemPWSTR::from(raw).to_string();
    (!id.is_empty() && id.len() <= 256).then_some(id)
}

pub(super) fn parse_attached_target(
    payload: &str,
    parent_session_id: Option<String>,
) -> Option<OopifSession> {
    if payload.len() > 16_384 {
        return None;
    }
    let value: Value = serde_json::from_str(payload).ok()?;
    if value["targetInfo"]["type"].as_str() != Some("iframe") {
        return None;
    }
    let session_id = value["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)?
        .to_owned();
    let target_id = value["targetInfo"]["targetId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)?
        .to_owned();
    Some(OopifSession {
        session_id,
        target_id,
        parent_session_id,
    })
}

pub(super) fn parse_detached_session(payload: &str) -> Option<String> {
    if payload.len() > 4096 {
        return None;
    }
    let value: Value = serde_json::from_str(payload).ok()?;
    value["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .map(str::to_owned)
}

pub(super) fn record_active(label: &str, session: OopifSession) -> bool {
    let Ok(mut map) = ACTIVE_OOPIFS.lock() else {
        return false;
    };
    let list = map.entry(label.to_owned()).or_default();
    if list
        .iter()
        .any(|item| item.session_id == session.session_id)
        || list.len() >= MAX_OOPIF_SESSIONS
    {
        return false;
    }
    if depth_of(list, session.parent_session_id.as_deref()) >= MAX_OOPIF_DEPTH {
        return false;
    }
    list.push(session);
    true
}

pub(super) fn remove_active(label: &str, session_id: &str) {
    if let Ok(mut map) = ACTIVE_OOPIFS.lock()
        && let Some(list) = map.get_mut(label)
    {
        list.retain(|item| item.session_id != session_id);
    }
}

pub(super) fn clear_active(label: &str) {
    if let Ok(mut map) = ACTIVE_OOPIFS.lock() {
        map.remove(label);
    }
}

pub(super) fn snapshot_active(label: &str) -> Vec<OopifSession> {
    ACTIVE_OOPIFS
        .lock()
        .ok()
        .and_then(|map| map.get(label).cloned())
        .unwrap_or_default()
}

pub(super) fn depth_of<'a>(sessions: &'a [OopifSession], mut parent: Option<&'a str>) -> usize {
    let mut depth = 0;
    while let Some(sid) = parent {
        depth += 1;
        if depth >= MAX_OOPIF_DEPTH {
            return depth;
        }
        parent = sessions
            .iter()
            .find(|item| item.session_id == sid)
            .and_then(|item| item.parent_session_id.as_deref());
    }
    depth
}

/// Enables nested auto-attach and inspect mode on a newly attached OOPIF
/// iframe session without blocking the UI thread.
pub(super) fn enable_session_inspect_async(core: &ICoreWebView2, session_id: String) {
    let fallback_core = core.clone();
    let fallback_sid = session_id.clone();
    let attached_done =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |outcome, _| {
            if outcome.is_err() {
                let noop =
                    CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                call_session_async(
                    &fallback_core,
                    Some(&fallback_sid),
                    "Target.setAutoAttach",
                    AUTO_ATTACH_FALLBACK,
                    &noop,
                );
            }
            Ok(())
        }));
    call_session_async(
        core,
        Some(&session_id),
        "Target.setAutoAttach",
        AUTO_ATTACH_FILTERED,
        &attached_done,
    );
    let steps = Rc::new(vec![
        ("DOM.enable", "{}".to_owned()),
        ("Overlay.enable", "{}".to_owned()),
        ("DOM.getDocument", r#"{"depth":0,"pierce":true}"#.to_owned()),
        ("Overlay.setInspectMode", inspect_params()),
    ]);
    run_session_steps(core.clone(), session_id, steps, 0);
}

fn run_session_steps(
    core: ICoreWebView2,
    session_id: String,
    steps: Rc<Vec<(&'static str, String)>>,
    index: usize,
) {
    let Some((method, params)) = steps.get(index) else {
        return;
    };
    let (next_core, next_sid, next_steps) = (core.clone(), session_id.clone(), steps.clone());
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |outcome, _| {
        if outcome.is_ok() {
            run_session_steps(next_core, next_sid, next_steps, index + 1);
        }
        Ok(())
    }));
    call_session_async(&core, Some(&session_id), method, params, &done);
}

pub(super) fn call_session_async(
    core: &ICoreWebView2,
    session_id: Option<&str>,
    method: &str,
    params: &str,
    done: &ICoreWebView2CallDevToolsProtocolMethodCompletedHandler,
) {
    let (method_w, params_w) = (cdp::wide(method), cdp::wide(params));
    let Some(session_id) = session_id.filter(|id| !id.is_empty()) else {
        // SAFETY: `core` is live on the UI STA thread; `method_w` and `params_w` are NUL-terminated UTF-16 buffers live for the call.
        let _ = unsafe {
            core.CallDevToolsProtocolMethod(
                PCWSTR(method_w.as_ptr()),
                PCWSTR(params_w.as_ptr()),
                done,
            )
        };
        return;
    };
    let session_w = cdp::wide(session_id);
    if let Ok(core11) = core.cast::<ICoreWebView2_11>() {
        // SAFETY: `core11` is live on the UI STA thread; `session_w`, `method_w`, and `params_w` are NUL-terminated UTF-16 buffers live for the call.
        let _ = unsafe {
            core11.CallDevToolsProtocolMethodForSession(
                PCWSTR(session_w.as_ptr()),
                PCWSTR(method_w.as_ptr()),
                PCWSTR(params_w.as_ptr()),
                done,
            )
        };
    }
}

pub(super) fn enable_auto_attach(
    webview: &Webview,
    session_id: Option<&str>,
    timeout: Duration,
) -> Result<(), BrowserFailure> {
    if cdp::call_session(
        webview,
        session_id,
        "Target.setAutoAttach",
        AUTO_ATTACH_FILTERED,
        4096,
        timeout,
    )
    .is_ok()
    {
        return Ok(());
    }
    cdp::call_session(
        webview,
        session_id,
        "Target.setAutoAttach",
        AUTO_ATTACH_FALLBACK,
        4096,
        timeout,
    )
    .map(drop)
}

pub(super) fn disable_auto_attach(webview: &Webview, session_id: Option<&str>, timeout: Duration) {
    let _ = cdp::call_session(
        webview,
        session_id,
        "Target.setAutoAttach",
        AUTO_ATTACH_OFF,
        4096,
        timeout,
    );
}

pub(super) fn probe_oopifs(
    webview: &Webview,
    timeout: Duration,
) -> Result<Vec<OopifSession>, BrowserFailure> {
    let deadline = Instant::now() + timeout;
    let probe_id = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let discovered = Arc::new(Mutex::new(Vec::<OopifSession>::new()));
    register_probe(webview, probe_id, discovered.clone(), deadline)?;

    let mut frontier: Vec<Option<String>> = vec![None];
    let mut result = Ok(());
    for _ in 0..MAX_OOPIF_DEPTH {
        let before_len = discovered.lock().map(|list| list.len()).unwrap_or(0);
        for sid in &frontier {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                result = Err(BrowserFailure::Unavailable);
                break;
            }
            let _ = enable_auto_attach(webview, sid.as_deref(), left);
        }
        if result.is_err() {
            break;
        }
        let next: Vec<Option<String>> = discovered
            .lock()
            .ok()
            .map(|list| {
                list[before_len..]
                    .iter()
                    .map(|session| Some(session.session_id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if next.is_empty()
            || discovered
                .lock()
                .is_ok_and(|list| list.len() >= MAX_OOPIF_SESSIONS)
        {
            break;
        }
        frontier = next;
    }

    unregister_probe(webview, probe_id);
    let sessions = discovered
        .lock()
        .map(|list| list.clone())
        .unwrap_or_default();
    if result.is_err() {
        finish_oopif_probe(webview, &sessions, Duration::from_secs(1));
        return Err(BrowserFailure::Unavailable);
    }
    Ok(sessions)
}

pub(super) fn finish_oopif_probe(webview: &Webview, sessions: &[OopifSession], timeout: Duration) {
    let step = timeout.min(Duration::from_secs(1));
    for session in sessions.iter().rev() {
        disable_auto_attach(webview, Some(&session.session_id), step);
    }
    disable_auto_attach(webview, None, step);
}

fn register_probe(
    webview: &Webview,
    probe_id: u64,
    discovered: Arc<Mutex<Vec<OopifSession>>>,
    deadline: Instant,
) -> Result<(), BrowserFailure> {
    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |platform| {
            let registered = (|| {
                // SAFETY: `with_webview` executes on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|_| BrowserFailure::Unavailable)?;
                let name = cdp::wide("Target.attachedToTarget");
                // SAFETY: `core` is live on the UI STA thread and `name` is a NUL-terminated UTF-16 event name.
                let source =
                    unsafe { core.GetDevToolsProtocolEventReceiver(PCWSTR(name.as_ptr())) }
                        .map_err(|_| BrowserFailure::Unavailable)?;
                let handler =
                    DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut raw = PWSTR::null();
                            // SAFETY: `args` is a live COM event-args interface during the callback; `CoTaskMemPWSTR` frees `raw`.
                            unsafe { args.ParameterObjectAsJson(&mut raw)? };
                            let payload = CoTaskMemPWSTR::from(raw).to_string();
                            let parent = event_session_id(&args);
                            if let Some(session) = parse_attached_target(&payload, parent)
                                && let Ok(mut list) = discovered.lock()
                                && list.len() < MAX_OOPIF_SESSIONS
                                && !list
                                    .iter()
                                    .any(|item| item.session_id == session.session_id)
                            {
                                list.push(session);
                            }
                        }
                        Ok(())
                    }));
                let mut token = 0;
                // SAFETY: `source` is a live COM event receiver on the UI STA thread and `&mut token` receives the registration token.
                unsafe { source.add_DevToolsProtocolEventReceived(&handler, &mut token) }
                    .map_err(|_| BrowserFailure::Unavailable)?;
                PROBE_RECEIVERS.with(|map| map.borrow_mut().insert(probe_id, (source, token)));
                Ok(())
            })();
            let _ = sender.send(registered);
        })
        .map_err(|_| BrowserFailure::Unavailable)?;
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(BrowserFailure::Unavailable);
    }
    receiver
        .recv_timeout(left)
        .map_err(|_| BrowserFailure::Unavailable)?
}

fn unregister_probe(webview: &Webview, probe_id: u64) {
    let (sender, receiver) = mpsc::sync_channel(1);
    if webview
        .with_webview(move |_| {
            let removed = PROBE_RECEIVERS.with(|map| map.borrow_mut().remove(&probe_id));
            if let Some((source, token)) = removed {
                // SAFETY: `source` is an apartment-bound COM receiver accessed on the UI STA thread with its registered `token`.
                let _ = unsafe { source.remove_DevToolsProtocolEventReceived(token) };
            }
            let _ = sender.send(());
        })
        .is_ok()
    {
        let _ = receiver.recv_timeout(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_iframe_targets_and_enforces_active_bounds() {
        let iframe = r#"{"sessionId":"s-1","targetInfo":{"targetId":"f-1","type":"iframe"}}"#;
        let worker = r#"{"sessionId":"s-w","targetInfo":{"targetId":"w-1","type":"worker"}}"#;
        assert_eq!(
            parse_attached_target(iframe, None),
            Some(OopifSession {
                session_id: "s-1".into(),
                target_id: "f-1".into(),
                parent_session_id: None,
            })
        );
        assert_eq!(parse_attached_target(worker, None), None);
        assert_eq!(
            parse_detached_session(r#"{"sessionId":"s-1"}"#),
            Some("s-1".into())
        );

        let tab = "browser-oopif-unit-test";
        clear_active(tab);
        for index in 0..(MAX_OOPIF_SESSIONS + 3) {
            let admitted = record_active(
                tab,
                OopifSession {
                    session_id: format!("s-{index}"),
                    target_id: format!("f-{index}"),
                    parent_session_id: None,
                },
            );
            assert_eq!(admitted, index < MAX_OOPIF_SESSIONS);
        }
        assert_eq!(snapshot_active(tab).len(), MAX_OOPIF_SESSIONS);
        remove_active(tab, "s-0");
        assert_eq!(snapshot_active(tab).len(), MAX_OOPIF_SESSIONS - 1);
        clear_active(tab);
        assert!(snapshot_active(tab).is_empty());
    }
}
