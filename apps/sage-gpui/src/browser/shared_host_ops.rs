//! Leaf CDP identity and measured window-bounds helpers for `SharedBrowserHost` (`W56-P2-2`).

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

pub(super) fn apply_client_identity(
    bus: &CdpPipeBus,
    sid: &str,
    identity: &ClientIdentity,
    is_worker: bool,
) {
    let method = if is_worker {
        let _ = bus.send_command_async(
            Some(sid),
            "Network.enable",
            json!({ "maxTotalBufferSize": 1_048_576, "maxResourceBufferSize": 262_144, "maxPostDataSize": 0 }),
        );
        let _ = bus.send_command_async(
            Some(sid),
            "Network.setExtraHTTPHeaders",
            identity.worker_extra_headers.clone(),
        );
        "Network.setUserAgentOverride"
    } else {
        "Emulation.setUserAgentOverride"
    };
    let _ = bus.send_command_async(Some(sid), method, identity.ua_override.clone());
    identity_trace(format_args!(
        "apply_client_identity sid={sid} is_worker={is_worker} method={method}"
    ));
}

/// W56-P2-2: measures real Chromium window chrome overhead once per `window_id` from
/// `Browser.getWindowForTarget` minus `Page.getLayoutMetrics`, then resizes (growing or
/// shrinking) outer bounds to exact `(css_w + chrome_w, css_h + chrome_h)`.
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
    css_w: u32,
    css_h: u32,
) {
    let (want_w, want_h) = (css_w.clamp(240, 4096), css_h.clamp(240, 4096));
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
