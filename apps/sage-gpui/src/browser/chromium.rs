//! Lazy opt-in OS Chromium/Edge headless CDP session with deterministic cleanup.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Child;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
#[cfg(windows)]
use sage_process::job::JobBoundary;
use serde_json::{Value, json};

use super::cdp_ws::{CdpWs, wipe_string};
use super::chromium_launch::{
    LaunchedTarget, detect_chromium_binary, remove_profile_dir_retry, spawn_headless_target,
};
use super::dom_scripts::{
    AutofillOutcome, build_autofill_script, build_find_script, build_inspect_script,
    encode_json_string_prealloc, parse_autofill_outcome, parse_inspected_element,
};
use super::fetch::validate_and_normalize_url;

const MAX_CDP_EVENTS_PER_CALL: usize = 256;
const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(super) enum CdpError {
    Transport(String),
    Command(String),
}

impl CdpError {
    pub(super) fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Transport(msg) | Self::Command(msg) => msg,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FrameSnapshot {
    pub png_bytes: Vec<u8>,
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

#[derive(Debug, Clone)]
pub(super) struct InspectedElement {
    pub selector: String,
    pub tag: String,
    pub id: String,
    pub classes: Vec<String>,
    pub accessible_label: String,
    pub text_snippet: String,
    pub rect: [f64; 4],
    pub url: String,
}

pub(super) struct ChromiumSession {
    child: Child,
    #[cfg(windows)]
    job: Option<JobBoundary>,
    profile_dir: PathBuf,
    ws: CdpWs,
    next_id: u64,
    viewport_width: u32,
    viewport_height: u32,
    device_scale: f64,
    mobile: bool,
}

impl Drop for ChromiumSession {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            let _ = job.terminate();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        remove_profile_dir_retry(&self.profile_dir);
    }
}

impl ChromiumSession {
    pub(super) fn launch(
        width: u32,
        height: u32,
        scale: f64,
        mobile: bool,
    ) -> Result<Self, String> {
        let binary = detect_chromium_binary().ok_or_else(|| {
            "No Chromium, Chrome, or Edge binary found on this machine.".to_owned()
        })?;
        let LaunchedTarget {
            mut child,
            #[cfg(windows)]
            mut job,
            profile_dir,
            page_ws,
        } = spawn_headless_target(&binary, width, height)?;
        let ws = match CdpWs::connect(&page_ws) {
            Ok(ws) => ws,
            Err(err) => {
                #[cfg(windows)]
                if let Some(job) = job.take() {
                    let _ = job.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                remove_profile_dir_retry(&profile_dir);
                return Err(err);
            }
        };
        let mut session = Self {
            child,
            #[cfg(windows)]
            job,
            profile_dir,
            ws,
            next_id: 1,
            viewport_width: width,
            viewport_height: height,
            device_scale: scale,
            mobile,
        };
        session
            .send_cdp("Page.enable", json!({}))
            .map_err(CdpError::into_message)?;
        session
            .apply_device_metrics()
            .map_err(CdpError::into_message)?;
        Ok(session)
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<FrameSnapshot, CdpError> {
        let normalized = validate_and_normalize_url(url).map_err(CdpError::Command)?;
        let nav = self.send_cdp("Page.navigate", json!({ "url": normalized.as_str() }))?;
        if let Some(err) = nav.get("errorText").and_then(Value::as_str)
            && !err.is_empty()
        {
            return Err(CdpError::Command(format!("Navigation failed: {err}")));
        }
        self.wait_for_ready();
        self.capture_frame()
    }

    pub(super) fn go_back(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.step_history(-1)
    }

    pub(super) fn go_forward(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.step_history(1)
    }

    pub(super) fn reload(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.send_cdp("Page.reload", json!({ "ignoreCache": false }))?;
        self.wait_for_ready();
        self.capture_frame()
    }

    pub(super) fn set_viewport(
        &mut self,
        width: u32,
        height: u32,
        scale: f64,
        mobile: bool,
    ) -> Result<FrameSnapshot, CdpError> {
        self.viewport_width = width.clamp(240, 2560);
        self.viewport_height = height.clamp(240, 2560);
        self.device_scale = scale.clamp(0.5, 2.0);
        self.mobile = mobile;
        self.apply_device_metrics()?;
        thread::sleep(Duration::from_millis(80));
        self.capture_frame()
    }

    pub(super) fn capture_frame(&mut self) -> Result<FrameSnapshot, CdpError> {
        let (title, url, can_go_back, can_go_forward) = self.read_nav_state()?;
        let shot = self.send_cdp("Page.captureScreenshot", json!({ "format": "png" }))?;
        let b64 = shot["data"].as_str().ok_or_else(|| {
            CdpError::Command("CDP screenshot response missing image data".into())
        })?;
        let png_bytes = STANDARD
            .decode(b64)
            .map_err(|e| CdpError::Command(format!("Failed to decode screenshot PNG: {e}")))?;
        if png_bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(CdpError::Command(
                "Captured screenshot exceeds 16 MiB cap".into(),
            ));
        }
        Ok(FrameSnapshot {
            png_bytes,
            title,
            url,
            can_go_back,
            can_go_forward,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
        })
    }

    pub(super) fn click_at(&mut self, x: f64, y: f64) -> Result<FrameSnapshot, CdpError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CdpError::Command("Invalid click coordinates".to_owned()));
        }
        for kind in ["mousePressed", "mouseReleased"] {
            self.send_cdp(
                "Input.dispatchMouseEvent",
                json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 }),
            )?;
        }
        thread::sleep(Duration::from_millis(160));
        self.capture_frame()
    }

    pub(super) fn scroll_by(&mut self, dy: f64) -> Result<FrameSnapshot, CdpError> {
        if !dy.is_finite() {
            return Err(CdpError::Command("Invalid scroll delta".to_owned()));
        }
        let cx = f64::from(self.viewport_width) * 0.5;
        let cy = f64::from(self.viewport_height) * 0.5;
        self.send_cdp(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseWheel", "x": cx, "y": cy, "deltaX": 0.0, "deltaY": dy }),
        )?;
        thread::sleep(Duration::from_millis(70));
        self.capture_frame()
    }

    pub(super) fn find_in_page(&mut self, query: &str) -> Result<usize, CdpError> {
        let Some(expr) = build_find_script(query).map_err(CdpError::Command)? else {
            return Ok(0);
        };
        Ok(self.eval_value(&expr)?.as_u64().unwrap_or(0) as usize)
    }

    pub(super) fn inspect_at(&mut self, x: f64, y: f64) -> Result<InspectedElement, CdpError> {
        let expr = build_inspect_script(x, y).map_err(CdpError::Command)?;
        let val = self.eval_value(&expr)?;
        parse_inspected_element(&val).map_err(CdpError::Command)
    }

    pub(super) fn autofill_credentials(
        &mut self,
        expected_origin: &str,
        username: &str,
        password: &sage_browser::PasswordSecret,
    ) -> Result<(AutofillOutcome, Option<FrameSnapshot>), CdpError> {
        let tree = self.send_cdp("Page.getFrameTree", json!({}))?;
        let frame_id = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CdpError::Command("Failed to resolve top browser frame.".into()))?
            .to_owned();
        let world = self.send_cdp(
            "Page.createIsolatedWorld",
            json!({ "frameId": frame_id, "worldName": "sage_autofill" }),
        )?;
        let context_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Failed to create isolated autofill world.".into()))?;
        let mut expr = build_autofill_script(expected_origin, username, password.expose())
            .map_err(CdpError::Command)?;
        let outcome = parse_autofill_outcome(&self.eval_in_context_wiped(context_id, &mut expr)?);
        if outcome.origin_mismatch {
            return Err(CdpError::Command(
                "Page origin changed before autofill; aborted for safety.".into(),
            ));
        }
        let snap = match self.capture_frame() {
            Ok(s) => Some(s),
            Err(_) if outcome.filled_password || outcome.filled_username => None,
            Err(err) => return Err(err),
        };
        Ok((outcome, snap))
    }

    fn step_history(&mut self, delta: isize) -> Result<FrameSnapshot, CdpError> {
        let hist = self.send_cdp("Page.getNavigationHistory", json!({}))?;
        let idx = hist["currentIndex"].as_i64().unwrap_or(0) as isize;
        let entries = hist["entries"]
            .as_array()
            .ok_or_else(|| CdpError::Command("Missing history".into()))?;
        let target = idx + delta;
        if target < 0 || target as usize >= entries.len() {
            return self.capture_frame();
        }
        let id = entries[target as usize]["id"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Missing id".into()))?;
        self.send_cdp("Page.navigateToHistoryEntry", json!({ "entryId": id }))?;
        self.wait_for_ready();
        self.capture_frame()
    }

    fn read_nav_state(&mut self) -> Result<(String, String, bool, bool), CdpError> {
        let hist = match self.send_cdp("Page.getNavigationHistory", json!({})) {
            Ok(h) => h,
            Err(e) if e.is_transport() => return Err(e),
            Err(_) => return Ok((String::new(), String::new(), false, false)),
        };
        let idx = hist["currentIndex"].as_u64().unwrap_or(0) as usize;
        let entries = hist["entries"].as_array();
        let cur = entries.and_then(|e| e.get(idx));
        let field = |k| cur.and_then(|v| v[k].as_str()).unwrap_or("").to_owned();
        Ok((
            field("title"),
            field("url"),
            idx > 0,
            idx + 1 < entries.map_or(0, Vec::len),
        ))
    }

    fn apply_device_metrics(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": self.viewport_width,
                "height": self.viewport_height,
                "deviceScaleFactor": self.device_scale,
                "mobile": self.mobile,
            }),
        )
        .map(|_| ())
    }

    fn wait_for_ready(&mut self) {
        for _ in 0..14 {
            thread::sleep(Duration::from_millis(100));
            match self.eval_value("document.readyState") {
                Ok(v) if matches!(v.as_str(), Some("complete" | "interactive")) => {
                    thread::sleep(Duration::from_millis(120));
                    return;
                }
                Err(err) if err.is_transport() => return,
                _ => {}
            }
        }
    }

    fn eval_value(&mut self, expression: &str) -> Result<Value, CdpError> {
        let res = self.send_cdp(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        Ok(res["result"]["value"].clone())
    }

    fn eval_in_context_wiped(
        &mut self,
        context_id: i64,
        expression: &mut String,
    ) -> Result<Value, CdpError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let encoded = encode_json_string_prealloc(expression.as_str());
        wipe_string(expression);
        let mut expr_js =
            encoded.map_err(|()| CdpError::Command("Failed to encode autofill script.".into()))?;
        let mut payload = String::with_capacity(expr_js.len() + 128);
        let _ = write!(
            payload,
            r#"{{"id":{id},"method":"Runtime.evaluate","params":{{"contextId":{context_id},"expression":{expr_js},"returnByValue":true}}}}"#
        );
        wipe_string(&mut expr_js);
        let res = self.send_cdp_sensitive(id, "Runtime.evaluate", &mut payload)?;
        if res.get("exceptionDetails").is_some() {
            return Err(CdpError::Command("Autofill script failed in page.".into()));
        }
        Ok(res["result"]["value"].clone())
    }

    fn send_cdp_sensitive(
        &mut self,
        id: u64,
        method: &str,
        payload: &mut String,
    ) -> Result<Value, CdpError> {
        self.ws
            .send_text_wiped(payload)
            .map_err(CdpError::Transport)?;
        self.recv_cdp_response(id, method)
    }

    fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws.send_text(&payload).map_err(CdpError::Transport)?;
        self.recv_cdp_response(id, method)
    }

    fn recv_cdp_response(&mut self, id: u64, method: &str) -> Result<Value, CdpError> {
        for _ in 0..MAX_CDP_EVENTS_PER_CALL {
            let raw = self.ws.recv_text().map_err(CdpError::Transport)?;
            let msg: Value = serde_json::from_str(&raw)
                .map_err(|e| CdpError::Transport(format!("Bad CDP JSON: {e}")))?;
            if msg["id"].as_u64() == Some(id) {
                if let Some(err) = msg.get("error") {
                    let text = err["message"].as_str().unwrap_or("CDP error");
                    return Err(CdpError::Command(format!("CDP {method}: {text}")));
                }
                return Ok(msg["result"].clone());
            }
        }
        Err(CdpError::Transport(format!(
            "CDP {method}: response not received within event cap"
        )))
    }
}
