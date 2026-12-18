//! Leaf CDP identity, page-session bookkeeping and measured window-bounds helpers for
//! `SharedBrowserHost` (`W56-P2-2`, `W57-P2-1`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::cdp_pipe::CdpPipeBus;
use super::cdp_wire::lock;
use super::chromium_launch::ClientIdentity;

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

/// W56-P2-2: measures real Chromium window chrome overhead once per `window_id` from
/// `Browser.getWindowForTarget` minus `Page.getLayoutMetrics`, then resizes (growing or
/// shrinking) outer bounds to exact `(dip_w + chrome_w, dip_h + chrome_h)`, where `dip_*` is the
/// window content size in host DIPs that covers the tab's emulated viewport (`PR03-LIVE-D1`).
#[expect(
    clippy::too_many_arguments,
    reason = "leaf helper avoiding module cycle"
)]
pub(super) fn ensure_window_covers(
    bus: &CdpPipeBus,
    chrome_overhead: &Mutex<HashMap<i64, (u32, u32)>>,
    window_dims: &Mutex<HashMap<i64, (u32, u32)>>,
    warned: &AtomicBool,
    target_id: &str,
    session_id: &str,
    dip_w: u32,
    dip_h: u32,
) {
    let (want_w, want_h) = (dip_w.clamp(240, 4096), dip_h.clamp(240, 4096));
    let t = super::cdp_pipe::INPUT_TIMEOUT;
    let win = match bus.send_command_timeout(
        None,
        "Browser.getWindowForTarget",
        json!({ "targetId": target_id }),
        t,
    ) {
        Ok(v) => v,
        Err(err) => {
            if !warned.swap(true, Ordering::AcqRel) {
                tracing::warn!(error = %err.into_message(), "Browser.getWindowForTarget failed");
            }
            return;
        }
    };
    let Some(window_id) = win["windowId"].as_i64() else {
        return;
    };
    let chrome = {
        let cached = lock(chrome_overhead).get(&window_id).copied();
        if let Some(pad) = cached {
            pad
        } else {
            let outer_w = win["bounds"]["width"].as_u64().unwrap_or(0) as u32;
            let outer_h = win["bounds"]["height"].as_u64().unwrap_or(0) as u32;
            let measured = bus
                .send_command_timeout(Some(session_id), "Page.getLayoutMetrics", json!({}), t)
                .ok()
                .and_then(|lm| {
                    let vp = lm
                        .get("cssVisualViewport")
                        .or_else(|| lm.get("visualViewport"))
                        .or_else(|| lm.get("layoutViewport"))?;
                    let iw = vp["clientWidth"].as_f64()?.round() as u32;
                    let ih = vp["clientHeight"].as_f64()?.round() as u32;
                    (outer_w >= iw && outer_h >= ih && iw > 0 && ih > 0).then(|| {
                        (
                            outer_w.saturating_sub(iw).min(256),
                            outer_h.saturating_sub(ih).min(320),
                        )
                    })
                });
            let pad = measured.unwrap_or((0, 0));
            if measured.is_some() {
                lock(chrome_overhead).insert(window_id, pad);
            }
            pad
        }
    };
    if lock(window_dims).get(&window_id).copied() == Some((want_w, want_h)) {
        return;
    }
    let bounds = json!({
        "windowId": window_id,
        "bounds": {
            "width": want_w.saturating_add(chrome.0),
            "height": want_h.saturating_add(chrome.1),
        }
    });
    match bus.send_command_timeout(None, "Browser.setWindowBounds", bounds, t) {
        Ok(_) => {
            lock(window_dims).insert(window_id, (want_w, want_h));
        }
        Err(err) => {
            if !warned.swap(true, Ordering::AcqRel) {
                tracing::warn!(error = %err.into_message(), "Browser.setWindowBounds failed");
            }
        }
    }
}
