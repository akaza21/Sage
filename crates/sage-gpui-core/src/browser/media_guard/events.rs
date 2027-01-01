//! Per-session CDP navigation, screencast, and OOPIF target event handling for `AudioGuard`.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::cdp_pipe::{CdpError, CdpPipeBus};
use super::{AudioGuard, MAX_CHILD_IFRAME_SESSIONS};

const STREAM_QUIET: Duration = Duration::from_millis(150);

pub(in super::super) fn ack_screencast_frame(
    bus: &CdpPipeBus,
    session_id: &str,
    msg: &Value,
) -> Result<(), CdpError> {
    if let Some(sc_id) = msg.pointer("/params/sessionId").and_then(Value::as_i64) {
        bus.send_command_async(
            Some(session_id),
            "Page.screencastFrameAck",
            json!({ "sessionId": sc_id }),
        )?;
    }
    Ok(())
}

pub(in super::super) fn frame_scroll(frame: &Value) -> Option<(f64, f64)> {
    let metadata = &frame["params"]["metadata"];
    let offset = |key| Some(metadata[key].as_f64()?.max(0.0));
    Some((offset("scrollOffsetX")?, offset("scrollOffsetY")?))
}

pub(in super::super) fn scrolled(from: (f64, f64), to: (f64, f64)) -> bool {
    (from.0 - to.0).abs() > 0.5 || (from.1 - to.1).abs() > 0.5
}

impl AudioGuard {
    pub(in super::super) fn handle_event(
        &mut self,
        bus: &CdpPipeBus,
        is_sandbox: bool,
        msg: &Value,
    ) {
        if is_sandbox {
            return;
        }
        let sid = msg["sessionId"].as_str().unwrap_or("");
        match msg["method"].as_str().unwrap_or("") {
            "Page.frameAttached" => {
                if let (Some(fid), Some(top)) = (
                    msg.pointer("/params/frameId").and_then(Value::as_str),
                    self.top_frame_id.as_deref(),
                ) {
                    super::super::downloads::register_child_frame(fid, top);
                }
            }
            "Page.frameNavigated" => {
                if msg
                    .pointer("/params/frame/parentId")
                    .and_then(Value::as_str)
                    .is_some()
                {
                    return;
                }
                if !sid.is_empty() {
                    self.remote_controls.remove(sid);
                    if let Some(fid) = msg
                        .pointer("/params/frame/id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        self.top_frame_id = Some(fid.to_owned());
                    }
                    let unreachable = msg
                        .pointer("/params/frame/unreachableUrl")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty());
                    let frame_url = msg
                        .pointer("/params/frame/url")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    self.top_frame_is_error =
                        unreachable || frame_url.starts_with("chrome-error://");
                    if !frame_url.is_empty() && frame_url != "about:blank" {
                        self.last_top_url = Some(frame_url.to_owned());
                        self.last_nav_same_document = false;
                        self.top_frame_nav_gen = self.top_frame_nav_gen.wrapping_add(1);
                        self.last_scroll = (0.0, 0.0);
                        self.nav_meta_dirty = true;
                    }
                }
            }
            "Page.frameStartedLoading" | "Page.frameStoppedLoading" => {
                if let Some(fid) = msg.pointer("/params/frameId").and_then(Value::as_str)
                    && self.top_frame_id.as_deref() == Some(fid)
                {
                    self.main_frame_loading =
                        Some(msg["method"].as_str() == Some("Page.frameStartedLoading"));
                }
            }
            "Page.loadEventFired" => {
                self.main_frame_loading = Some(false);
                self.nav_meta_dirty = true;
                if !self.top_frame_is_error
                    && let Some(url) = self.last_top_url.clone()
                {
                    self.favicon_pending_url = Some(url);
                }
            }
            "Page.navigatedWithinDocument" => {
                if let Some(url) = msg
                    .pointer("/params/url")
                    .and_then(Value::as_str)
                    .filter(|u| !u.is_empty())
                {
                    self.last_top_url = Some(url.to_owned());
                    self.last_nav_same_document = true;
                    self.nav_meta_dirty = true;
                    if !self.top_frame_is_error {
                        self.favicon_pending_url = Some(url.to_owned());
                    }
                }
            }
            "Target.attachedToTarget" => {
                let is_iframe = msg
                    .pointer("/params/targetInfo/type")
                    .and_then(Value::as_str)
                    == Some("iframe");
                if is_iframe
                    && let Some(child_sid) = msg
                        .pointer("/params/sessionId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    && !self.child_sessions.iter().any(|s| s == child_sid)
                    && self.child_sessions.len() < MAX_CHILD_IFRAME_SESSIONS
                {
                    let child_sid = child_sid.to_owned();
                    bus.register_session(child_sid.clone());
                    let _ = bus.send_command_async(Some(&child_sid), "Page.enable", json!({}));
                    if self.muted {
                        self.apply_mute_on_session(bus, &child_sid);
                    }
                    self.child_sessions.push(child_sid);
                }
            }
            "Target.targetInfoChanged" => {
                // W55 (P1/P2-2): treat targetInfoChanged strictly as a coalesced dirty signal;
                // never copy WebContents::GetTitle() URL fallbacks over authoritative <title>.
                self.title_dirty = true;
            }
            "Target.detachedFromTarget" => {
                if let Some(child_sid) = msg.pointer("/params/sessionId").and_then(Value::as_str) {
                    self.child_sessions.retain(|s| s != child_sid);
                    self.remote_controls.remove(child_sid);
                    self.doc_script_ids.remove(child_sid);
                    self.probe_installed.remove(child_sid);
                    bus.unregister_session(child_sid);
                }
            }
            _ => {}
        }
    }

    pub(in super::super) fn replace_screencast(&mut self, msg: Value) {
        let differs = |old: &Value| old["params"]["data"] != msg["params"]["data"];
        let skipped = self.pending_screencast.as_ref().is_some_and(differs);
        if skipped || self.stream_behind_since.is_some() {
            self.stream_behind_since = Some(Instant::now());
        }
        self.pending_screencast = Some(msg);
    }

    pub(in super::super) fn stream_stayed_behind(&self) -> bool {
        self.stream_behind_since
            .is_some_and(|since| since.elapsed() > STREAM_QUIET)
    }

    pub(in super::super) fn drain_events(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        is_sandbox: bool,
    ) {
        self.drain_events_with(bus, session_id, is_sandbox, |_| {});
    }

    pub(in super::super) fn drain_events_with(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        is_sandbox: bool,
        mut on_event: impl FnMut(&Value),
    ) {
        let mut sessions = Vec::with_capacity(1 + self.child_sessions.len());
        sessions.push(session_id.to_owned());
        sessions.extend(self.child_sessions.iter().cloned());
        for sid in sessions {
            for msg in bus.drain_session_events(&sid) {
                if msg["method"].as_str() == Some("Page.screencastFrame") {
                    let _ = ack_screencast_frame(bus, &sid, &msg);
                    if sid == session_id {
                        self.replace_screencast(msg);
                    }
                    continue;
                }
                on_event(&msg);
                self.handle_event(bus, is_sandbox, &msg);
            }
        }
    }
}
