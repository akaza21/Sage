//! Lazy opt-in OS Chromium/Edge headless CDP session with deterministic cleanup.

use std::path::PathBuf;
use std::process::Child;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
#[cfg(windows)]
use sage_process::job::JobBoundary;
use serde_json::{Value, json};

use super::cdp_ws::CdpWs;
use super::chromium_launch::{
    LaunchedTarget, detect_chromium_binary, remove_profile_dir_retry, spawn_headless_target,
};
use super::dom_scripts::{build_find_script, build_inspect_script, parse_inspected_element};
use super::fetch::validate_and_normalize_url;
use super::viewport_hygiene::emulated_color_scheme_params;

const MAX_CDP_EVENTS_PER_CALL: usize = 256;
pub(super) const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;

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
    pub image_bytes: Vec<u8>,
    pub is_jpeg: bool,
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
    pub(super) ws: CdpWs,
    pub(super) next_id: u64,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    device_scale: f64,
    mobile: bool,
    dark_mode: bool,
    pub(super) screencast_active: bool,
    pub(super) last_title: String,
    pub(super) last_url: String,
    pub(super) last_can_go_back: bool,
    pub(super) last_can_go_forward: bool,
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
        dark_mode: bool,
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
            dark_mode,
            screencast_active: false,
            last_title: String::new(),
            last_url: String::new(),
            last_can_go_back: false,
            last_can_go_forward: false,
        };
        session
            .send_cdp("Page.enable", json!({}))
            .map_err(CdpError::into_message)?;
        session
            .apply_device_metrics()
            .map_err(CdpError::into_message)?;
        session
            .apply_color_scheme()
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
        if self.screencast_active {
            let _ = self.stop_screencast();
            let _ = self.start_screencast();
        }
        thread::sleep(Duration::from_millis(80));
        self.capture_frame()
    }

    pub(super) fn capture_frame(&mut self) -> Result<FrameSnapshot, CdpError> {
        let (title, url, can_go_back, can_go_forward) = self.read_nav_state()?;
        let shot = self.send_cdp("Page.captureScreenshot", json!({ "format": "png" }))?;
        let b64 = shot["data"].as_str().ok_or_else(|| {
            CdpError::Command("CDP screenshot response missing image data".into())
        })?;
        let image_bytes = STANDARD
            .decode(b64)
            .map_err(|e| CdpError::Command(format!("Failed to decode screenshot PNG: {e}")))?;
        if image_bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(CdpError::Command(
                "Captured screenshot exceeds 16 MiB cap".into(),
            ));
        }
        Ok(FrameSnapshot {
            image_bytes,
            is_jpeg: false,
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
        thread::sleep(Duration::from_millis(120));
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
        let (title, url, back, fwd) = (
            field("title"),
            field("url"),
            idx > 0,
            idx + 1 < entries.map_or(0, Vec::len),
        );
        self.last_title.clone_from(&title);
        self.last_url.clone_from(&url);
        self.last_can_go_back = back;
        self.last_can_go_forward = fwd;
        Ok((title, url, back, fwd))
    }

    pub(super) fn set_color_scheme(&mut self, dark_mode: bool) -> Result<FrameSnapshot, CdpError> {
        self.dark_mode = dark_mode;
        self.apply_color_scheme()?;
        thread::sleep(Duration::from_millis(40));
        self.capture_frame()
    }

    fn apply_color_scheme(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Emulation.setEmulatedMedia",
            emulated_color_scheme_params(self.dark_mode),
        )
        .map(|_| ())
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
        for _ in 0..24 {
            thread::sleep(Duration::from_millis(50));
            match self.eval_value("document.readyState") {
                Ok(v) if v.as_str() == Some("complete") => {
                    thread::sleep(Duration::from_millis(40));
                    return;
                }
                Ok(v) if v.as_str() == Some("interactive") => {
                    thread::sleep(Duration::from_millis(80));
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

    pub(super) fn send_cdp_sensitive(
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

    pub(super) fn ack_screencast_frame(&mut self, session_id: i64) -> Result<(), CdpError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let payload = json!({
            "id": id,
            "method": "Page.screencastFrameAck",
            "params": { "sessionId": session_id },
        })
        .to_string();
        self.ws.send_text(&payload).map_err(CdpError::Transport)
    }

    pub(super) fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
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
            if msg["method"].as_str() == Some("Page.screencastFrame")
                && let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_i64)
            {
                let _ = self.ack_screencast_frame(sid);
                continue;
            }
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
