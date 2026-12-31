//! Viewport, color-scheme, lifecycle, and navigation-metadata helpers for `ChromiumSession`.

use std::fmt::Write as _;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cdp_wire::wipe_string;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::dom_scripts::{
    AutofillOutcome, build_autofill_script, encode_json_string_prealloc, parse_autofill_outcome,
};
use super::viewport_hygiene::emulated_color_scheme_params;

const READY_POLL: Duration = Duration::from_millis(120);

impl ChromiumSession {
    pub(super) fn set_viewport(
        &mut self,
        vp: super::warm_start::ViewportSpec,
    ) -> Result<FrameSnapshot, CdpError> {
        let mobile_changed = self.mobile != vp.mobile;
        self.viewport_width = vp.css_width.clamp(240, 4096);
        self.viewport_height = vp.css_height.clamp(240, 4096);
        self.zoom = vp.zoom.clamp(0.5, 2.0);
        self.display_scale = vp.display_scale.clamp(1.0, 4.0);
        self.device_scale = vp.device_scale.clamp(0.5, 4.0);
        self.mobile = vp.mobile;
        let streaming = self.screencast_active;
        let _ = self.stop_screencast();
        if !self.frozen {
            self.ensure_front(true);
        }
        self.apply_device_metrics()?;
        if mobile_changed
            && self.sandbox.is_none()
            && !self.last_url.is_empty()
            && !self.last_url.starts_with("about:")
        {
            self.drain_and_process_events();
            let _ = self.send_cdp("Page.reload", json!({ "ignoreCache": true }));
            thread::sleep(Duration::from_millis(200));
            self.wait_for_ready();
        } else {
            thread::sleep(Duration::from_millis(80));
        }
        let snap = self.capture_frame_with_timeout(super::cdp_pipe::INPUT_TIMEOUT)?;
        if streaming {
            let _ = self.start_screencast();
        }
        Ok(snap)
    }

    pub(super) fn set_color_scheme(&mut self, dark_mode: bool) -> Result<FrameSnapshot, CdpError> {
        self.dark_mode = dark_mode;
        self.send_cdp_async(
            "Emulation.setEmulatedMedia",
            emulated_color_scheme_params(dark_mode),
        )?;
        if self.sandbox.is_some() {
            let payload = super::sandbox_bridge::theme_bridge_payload(dark_mode);
            let _ = self.push_sandbox_bridge_payload(&payload);
        }
        thread::sleep(Duration::from_millis(40));
        self.capture_frame()
    }

    fn collect_bridge_event(&mut self, msg: &Value) {
        if self.sandbox.is_some()
            && msg["method"].as_str() == Some("Runtime.bindingCalled")
            && msg.pointer("/params/name").and_then(Value::as_str)
                == Some(super::sandbox_bridge::SANDBOX_BRIDGE_BINDING)
            && let Some(raw) = msg.pointer("/params/payload").and_then(Value::as_str)
            && self.pending_bridge_msgs.len() < super::sandbox_bridge::MAX_BRIDGE_MSGS_PER_BATCH
            && raw.len() <= super::sandbox_bridge::MAX_BRIDGE_PAYLOAD_BYTES
        {
            self.pending_bridge_msgs.push(raw.to_owned());
        }
    }

    pub(super) fn handle_session_event(&mut self, msg: &Value) {
        self.record_console_event_if_subscribed(msg);
        self.collect_bridge_event(msg);
        self.audio
            .handle_event(&self.bus, self.sandbox.is_some(), msg);
    }

    pub(super) fn drain_and_process_events(&mut self) {
        let sub = self.console_subscribed && self.sandbox.is_none();
        let is_sandbox = self.sandbox.is_some();
        let pending = &mut self.pending_console;
        let bridge = &mut self.pending_bridge_msgs;
        self.audio
            .drain_events_with(&self.bus, &self.session_id, is_sandbox, |msg| {
                if sub {
                    super::console_drawer::push_pending_cdp_console(pending, msg);
                }
                if is_sandbox
                    && msg["method"].as_str() == Some("Runtime.bindingCalled")
                    && msg.pointer("/params/name").and_then(Value::as_str)
                        == Some(super::sandbox_bridge::SANDBOX_BRIDGE_BINDING)
                    && let Some(raw) = msg.pointer("/params/payload").and_then(Value::as_str)
                    && bridge.len() < super::sandbox_bridge::MAX_BRIDGE_MSGS_PER_BATCH
                    && raw.len() <= super::sandbox_bridge::MAX_BRIDGE_PAYLOAD_BYTES
                {
                    bridge.push(raw.to_owned());
                }
            });
    }

    pub(super) fn take_bridge_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_bridge_msgs)
    }

    pub(super) fn push_sandbox_bridge_payload(&mut self, payload: &Value) -> Result<(), CdpError> {
        if self.sandbox.is_none() {
            return Ok(());
        }
        let expr = super::sandbox_bridge::build_host_bridge_js(payload);
        self.send_cdp_async(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": false }),
        )
    }

    pub(super) fn clamp_title_wait(&self, base: Duration) -> Duration {
        if !self.audio.title_dirty {
            return base;
        }
        let elapsed = self.last_title_poll.map_or(Duration::MAX, |t| t.elapsed());
        let wait = Duration::from_millis(100).saturating_sub(elapsed);
        base.min(wait.max(Duration::from_millis(5)))
    }

    pub(super) fn read_title_again_soon(&mut self) {
        (self.audio.title_dirty, self.last_title_poll) = (true, Some(Instant::now()));
    }

    fn nav_meta_tuple(&self) -> (String, String, bool, bool, bool) {
        (
            self.last_title.clone(),
            self.last_url.clone(),
            self.last_can_go_back,
            self.last_can_go_forward,
            self.last_is_error_page,
        )
    }

    pub(super) fn take_nav_meta_update(&mut self) -> Option<(String, String, bool, bool, bool)> {
        self.drain_and_process_events();
        let poll_ready = self
            .last_title_poll
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(100));
        if !self.audio.nav_meta_dirty && !(self.audio.title_dirty && poll_ready) {
            return None;
        }
        if !self.audio.nav_meta_dirty {
            self.last_title_poll = Some(Instant::now());
        }
        let prev = self.nav_meta_tuple();
        if self
            .read_nav_state_timeout(super::cdp_pipe::INPUT_TIMEOUT)
            .is_err()
        {
            (self.audio.nav_meta_dirty, self.audio.title_dirty) = (false, false);
            return None;
        }
        let next = self.nav_meta_tuple();
        (next != prev && !next.1.is_empty()).then_some(next)
    }

    /// Parks a hidden tab (stops its screencast; the worker then idles without polling) or wakes
    /// it (drains events queued meanwhile). PR03-LIVE-D1: never `Page.setWebLifecycleState`. A
    /// CDP `frozen` -> `active` round trip leaves the page's task queues frozen (no timers, resize
    /// or wheel handling), so the woken pane froze on an upscaled compositor-only frame.
    pub(super) fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
        if frozen {
            let _ = self.stop_screencast();
        } else {
            self.drain_and_process_events();
        }
    }

    pub(super) fn wait_for_ready(&mut self) {
        self.wait_for_ready_for(None, false);
    }

    pub(super) fn wait_for_ready_for(&mut self, nav_frame_id: Option<&str>, same_document: bool) {
        let mut deadline = Instant::now() + Duration::from_millis(1200);
        let mut saw_dcl = false;
        let page_before = self.audio.top_frame_nav_gen;
        let mut last_asked = Instant::now();
        let mut queued = self.bus.drain_session_events(&self.session_id).into_iter();
        loop {
            let msg = match queued.next() {
                Some(m) => Some(m),
                None => {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        return;
                    };
                    match self
                        .bus
                        .try_recv_session_event(&self.session_id, rem.min(READY_POLL))
                    {
                        Ok(m) => m,
                        Err(_) => return,
                    }
                }
            };
            let msg = match msg {
                Some(frame) if frame["method"] == "Page.screencastFrame" => {
                    let _ = super::media_guard::ack_screencast_frame(
                        &self.bus,
                        &self.session_id,
                        &frame,
                    );
                    self.audio.pending_screencast = Some(frame);
                    if last_asked.elapsed() < READY_POLL {
                        continue;
                    }
                    None
                }
                other => other,
            };
            let Some(msg) = msg else {
                last_asked = Instant::now();
                match self.ready_state() {
                    Ok(v) if v.as_str() == Some("complete") => return,
                    Ok(v) if v.as_str() == Some("interactive") => {
                        if std::mem::replace(&mut saw_dcl, true) {
                            return;
                        }
                        deadline = deadline.min(Instant::now() + Duration::from_millis(80));
                    }
                    Err(err) if err.is_transport() => return,
                    Err(CdpError::Timeout(_)) if self.audio.top_frame_nav_gen == page_before => {
                        return;
                    }
                    _ => {}
                }
                continue;
            };
            let m = msg["method"].as_str().unwrap_or("");
            let top = nav_frame_id.or(self.audio.top_frame_id.as_deref());
            let fid = msg.pointer("/params/frameId").and_then(Value::as_str);
            let same_top = top.is_some() && fid == top;
            let done = m == "Page.loadEventFired"
                || (m == "Page.frameStoppedLoading" && same_top)
                || (same_document && m == "Page.navigatedWithinDocument" && same_top);
            if m == "Page.domContentEventFired" {
                saw_dcl = true;
                deadline = deadline.min(Instant::now() + Duration::from_millis(80));
            }
            self.handle_session_event(&msg);
            if done {
                return;
            }
        }
    }

    fn ready_state(&self) -> Result<Value, CdpError> {
        let state = self.bus.send_command_timeout(
            Some(&self.session_id),
            "Runtime.evaluate",
            json!({ "expression": "document.readyState", "returnByValue": true }),
            super::cdp_pipe::PAGE_ANSWER_TIMEOUT,
        )?;
        Ok(state["result"]["value"].clone())
    }

    pub(super) fn eval_value(&mut self, expression: &str) -> Result<Value, CdpError> {
        let p = json!({ "expression": expression, "returnByValue": true });
        Ok(self.send_cdp("Runtime.evaluate", p)?["result"]["value"].clone())
    }

    pub(super) fn autofill_credentials(
        &mut self,
        expected_origin: &str,
        username: &str,
        password: &sage_browser::PasswordSecret,
    ) -> Result<(AutofillOutcome, Option<FrameSnapshot>), CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Autofill is disabled in sandboxed preview.".into(),
            ));
        }
        let frame_id = self.fetch_top_frame_id()?;
        let world_params = json!({ "frameId": frame_id, "worldName": "sage_autofill" });
        let world = self.send_cdp("Page.createIsolatedWorld", world_params)?;
        let ctx_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Failed to create isolated autofill world.".into()))?;
        let mut expr = build_autofill_script(expected_origin, username, password.expose())
            .map_err(CdpError::Command)?;
        let out = parse_autofill_outcome(&self.eval_in_context_wiped(ctx_id, &mut expr)?);
        if out.origin_mismatch {
            return Err(CdpError::Command(
                "Page origin changed before autofill; aborted.".into(),
            ));
        }
        let snap = match self.capture_frame() {
            Ok(s) => Some(s),
            Err(_) if out.filled_password || out.filled_username => None,
            Err(e) => return Err(e),
        };
        Ok((out, snap))
    }

    fn eval_in_context_wiped(
        &mut self,
        context_id: i64,
        expression: &mut String,
    ) -> Result<Value, CdpError> {
        let id = self.bus.next_id();
        let sid_js = serde_json::to_string(&self.session_id)
            .map_err(|_| CdpError::Command("Failed to encode CDP session id.".into()))?;
        let encoded = encode_json_string_prealloc(expression.as_str());
        wipe_string(expression);
        let mut expr_js =
            encoded.map_err(|()| CdpError::Command("Failed to encode autofill script.".into()))?;
        let mut payload = String::with_capacity(expr_js.len() + sid_js.len() + 144);
        let _ = write!(
            payload,
            r#"{{"id":{id},"sessionId":{sid_js},"method":"Runtime.evaluate","params":{{"contextId":{context_id},"expression":{expr_js},"returnByValue":true}}}}"#
        );
        wipe_string(&mut expr_js);
        let res = self
            .bus
            .send_sensitive_command(id, "Runtime.evaluate", &mut payload)?;
        if res.get("exceptionDetails").is_some() {
            return Err(CdpError::Command("Autofill script failed in page.".into()));
        }
        Ok(res["result"]["value"].clone())
    }
}
