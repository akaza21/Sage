//! Leaf CDP identity, page-session bookkeeping and measured window-bounds helpers for
//! `SharedBrowserHost` (`W56-P2-2`, `W57-P2-1`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use super::cdp_pipe::{CdpPipeBus, INPUT_TIMEOUT};
use super::chromium_launch::ClientIdentity;
use sage_core::sync::lock;

pub(super) fn identity_trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("SAGE_BROWSER_IDENTITY_TRACE").is_some() {
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "[w56-id-trace] {args}");
    }
}

pub(super) fn close_target_async(bus: &CdpPipeBus, target_id: &str) {
    if !target_id.is_empty() {
        let _ =
            bus.send_command_async(None, "Target.closeTarget", json!({ "targetId": target_id }));
    }
}

/// Applies the desktop client identity to a freshly attached target before it runs.
///
/// W57-P2-1: dedicated workers get no command. They inherit the owning page's current
/// `Emulation.setUserAgentOverride` (UA string and `userAgentMetadata`, desktop or Mobile), and
/// stock Chrome sends no `Sec-CH-UA*` headers from them. Shared and service workers have no owning
/// page, so they get the UA override on their own session only.
pub(super) fn apply_client_identity(
    bus: &CdpPipeBus,
    sid: &str,
    identity: &ClientIdentity,
    target_type: Option<&str>,
) {
    let method = match target_type {
        Some("worker") => return,
        Some("shared_worker" | "service_worker") => "Network.setUserAgentOverride",
        _ => "Emulation.setUserAgentOverride",
    };
    let _ = bus.send_command_async(Some(sid), method, identity.ua_override.clone());
    identity_trace(format_args!(
        "apply_client_identity sid={sid} type={target_type:?} method={method}"
    ));
}

/// Page-target session bookkeeping for the shared host (`W57-P2-1`, `W57-P2-2`).
///
/// The browser-level auto-attach opens extra sessions on page targets (popups, and the first tab
/// when the guard installs). Chromium lets the identity override of any attached session win, so a
/// desktop identity pinned on such a duplicate silently defeats a tab's Mobile override. Sage
/// attaches to each target once; every other page session on it is detached when Sage claims it.
/// `front` is the session last brought to the foreground of the shared headless window: any new
/// page target (popup, probe, tab) takes the foreground and backgrounds the visible tab.
#[derive(Default)]
pub(super) struct PageSessions {
    owned: HashMap<String, String>,
    unclaimed: HashMap<String, Vec<String>>,
    front: Option<String>,
}

impl PageSessions {
    /// Records an attached page session (auto-attach, or the echo of Sage's own attach); true when
    /// Sage already owns the target through another session, so this one must be detached.
    pub(super) fn note_attached(&mut self, target_id: &str, sid: &str) -> bool {
        self.front = None;
        if let Some(own) = self.owned.get(target_id) {
            return own != sid;
        }
        self.unclaimed
            .entry(target_id.to_owned())
            .or_default()
            .push(sid.to_owned());
        false
    }

    pub(super) fn claim(&mut self, bus: &CdpPipeBus, target_id: &str, own_sid: &str) {
        for sid in self.unclaimed.remove(target_id).into_iter().flatten() {
            if sid != own_sid {
                detach_session_async(bus, &sid);
            }
        }
        self.owned.insert(target_id.to_owned(), own_sid.to_owned());
    }

    /// Drops a destroyed target; closing a page (not a worker) may hand the foreground elsewhere.
    pub(super) fn forget(&mut self, target_id: &str) {
        let was_page =
            self.owned.remove(target_id).is_some() | self.unclaimed.remove(target_id).is_some();
        if was_page {
            self.front = None;
        }
    }

    /// `force` fronts unconditionally; otherwise only a foreground lost to a new or closed
    /// target is reclaimed, so two visible tabs never ping-pong the shared window.
    pub(super) fn bring_to_front(&mut self, bus: &CdpPipeBus, sid: &str, force: bool) {
        if force || self.front.is_none() {
            let _ = bus.send_command_async(Some(sid), "Page.bringToFront", json!({}));
            self.front = Some(sid.to_owned());
        }
    }
}

pub(super) fn detach_session_async(bus: &CdpPipeBus, sid: &str) {
    let _ = bus.send_command_async(None, "Target.detachFromTarget", json!({ "sessionId": sid }));
}

#[derive(Default)]
pub(super) struct WindowSizes {
    chrome: Mutex<HashMap<i64, (u32, u32)>>,
    page: Mutex<HashMap<i64, (u32, u32)>>,
    warned: AtomicBool,
}

impl WindowSizes {
    fn send(&self, bus: &CdpPipeBus, method: &str, params: Value) -> Option<Value> {
        bus.send_command_timeout(None, method, params, INPUT_TIMEOUT)
            .inspect_err(|error| {
                if !self.warned.swap(true, Ordering::AcqRel) {
                    tracing::warn!(?error, "{method} failed");
                }
            })
            .ok()
    }

    /// W56-P2-2: measures real Chromium window chrome overhead once per `window_id` from
    /// `Browser.getWindowForTarget` minus `Page.getLayoutMetrics`, then resizes (growing or
    /// shrinking) outer bounds to exact `(css_w + chrome_w, css_h + chrome_h)`.
    pub(super) fn ensure_covers(
        &self,
        bus: &CdpPipeBus,
        target_id: &str,
        session_id: &str,
        css: (u32, u32),
    ) {
        let want = (css.0.clamp(240, 4096), css.1.clamp(240, 4096));
        let target = json!({ "targetId": target_id });
        let Some(win) = self.send(bus, "Browser.getWindowForTarget", target) else {
            return;
        };
        let Some(window_id) = win["windowId"].as_i64() else {
            return;
        };
        let known = lock(&self.chrome).get(&window_id).copied();
        let measured = known.or_else(|| {
            let pad = measure_window_chrome(bus, session_id, &win["bounds"])?;
            lock(&self.chrome).insert(window_id, pad);
            Some(pad)
        });
        let (chrome_w, chrome_h) = measured.unwrap_or_default();
        if lock(&self.page).get(&window_id) == Some(&want) {
            return;
        }
        let bounds = json!({
            "windowId": window_id,
            "bounds": { "width": want.0 + chrome_w, "height": want.1 + chrome_h },
        });
        if self.send(bus, "Browser.setWindowBounds", bounds).is_some() {
            lock(&self.page).insert(window_id, want);
        }
    }
}

fn measure_window_chrome(bus: &CdpPipeBus, sid: &str, outer: &Value) -> Option<(u32, u32)> {
    let layout = bus
        .send_command_timeout(Some(sid), "Page.getLayoutMetrics", json!({}), INPUT_TIMEOUT)
        .ok()?;
    let page = ["cssVisualViewport", "visualViewport", "layoutViewport"]
        .iter()
        .find_map(|name| layout.get(name))?;
    let chrome = |outer: &Value, inner: &Value, limit: u32| {
        let inner = inner.as_f64()?.round() as u32;
        let chrome = (outer.as_u64().unwrap_or(0) as u32).checked_sub(inner)?;
        (inner > 0).then(|| chrome.min(limit))
    };
    Some((
        chrome(&outer["width"], &page["clientWidth"], 256)?,
        chrome(&outer["height"], &page["clientHeight"], 320)?,
    ))
}
