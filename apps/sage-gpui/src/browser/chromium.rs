//! Lazy opt-in OS Chromium/Edge headless CDP session with deterministic cleanup.

use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::cdp_ws::CdpWs;
use super::chromium_launch::detect_chromium_binary;
use super::fetch::validate_and_normalize_url;
use super::shared_host::{BrowserTargetHandle, acquire_browser_target};
use super::viewport_hygiene::{
    ArtifactSandboxConfig, emulated_color_scheme_params, sandbox_fetch_command,
    sandbox_init_commands,
};
use crate::mermaid::viewers::ARTIFACT_TOKEN_HEADER;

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
    _target: BrowserTargetHandle,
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
    pub(super) sandbox: Option<ArtifactSandboxConfig>,
    pub(super) pending_new_tab_urls: Vec<String>,
}

impl ChromiumSession {
    pub(super) fn launch(
        width: u32,
        height: u32,
        scale: f64,
        mobile: bool,
        dark_mode: bool,
        sandbox: Option<ArtifactSandboxConfig>,
    ) -> Result<Self, String> {
        let binary = detect_chromium_binary().ok_or_else(|| {
            "No Chromium, Chrome, or Edge binary found on this machine.".to_owned()
        })?;
        let target = acquire_browser_target(
            &binary,
            width,
            height,
            sandbox.as_ref().map(|cfg| cfg.allowed_url.as_str()),
        )?;
        let ws = CdpWs::connect(target.page_ws())?;
        let mut session = Self {
            _target: target,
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
            sandbox,
            pending_new_tab_urls: Vec::new(),
        };
        session.init_page().map_err(CdpError::into_message)?;
        Ok(session)
    }

    fn init_page(&mut self) -> Result<(), CdpError> {
        self.send_cdp("Page.enable", json!({}))?;
        self.apply_device_metrics()?;
        self.apply_color_scheme()?;
        if let Some(cfg) = self.sandbox.clone() {
            for (method, params) in sandbox_init_commands(&cfg, ARTIFACT_TOKEN_HEADER) {
                self.send_cdp(method, params)?;
            }
        }
        Ok(())
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<FrameSnapshot, CdpError> {
        let normalized = validate_and_normalize_url(url).map_err(CdpError::Command)?;
        if self
            .sandbox
            .as_ref()
            .is_some_and(|cfg| cfg.allowed_url != normalized.as_str())
        {
            return Err(CdpError::Command(
                "Navigation blocked in sandboxed preview.".into(),
            ));
        }
        let nav = self.send_cdp("Page.navigate", json!({ "url": normalized.as_str() }))?;
        if let Some(err) = nav
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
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

    pub(super) fn start_screencast(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 75,
                "maxWidth": self.viewport_width,
                "maxHeight": self.viewport_height,
                "everyNthFrame": 1,
            }),
        )?;
        self.screencast_active = true;
        Ok(())
    }

    pub(super) fn stop_screencast(&mut self) -> Result<(), CdpError> {
        if !self.screencast_active {
            return Ok(());
        }
        self.screencast_active = false;
        self.send_cdp("Page.stopScreencast", json!({})).map(|_| ())
    }

    fn step_history(&mut self, delta: isize) -> Result<FrameSnapshot, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "History disabled in sandboxed preview.".into(),
            ));
        }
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

    pub(super) fn eval_value(&mut self, expression: &str) -> Result<Value, CdpError> {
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
        self.send_cdp_async(
            "Page.screencastFrameAck",
            json!({ "sessionId": session_id }),
        )
    }

    pub(super) fn handle_sandbox_cdp_event(&mut self, msg: &Value) -> Result<bool, CdpError> {
        let Some((method, params)) = self
            .sandbox
            .as_ref()
            .and_then(|cfg| sandbox_fetch_command(cfg, msg))
        else {
            return Ok(false);
        };
        self.send_cdp_async(method, params)?;
        Ok(true)
    }

    fn send_cdp_async(&mut self, method: &str, params: Value) -> Result<(), CdpError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws.send_text(&payload).map_err(CdpError::Transport)
    }

    pub(super) fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        let id = self.next_id;
        self.send_cdp_async(method, params)?;
        self.recv_cdp_response(id, method)
    }

    pub(super) fn handle_window_open_event(&mut self, msg: &Value) {
        if self.sandbox.is_some() || msg["method"].as_str() != Some("Page.windowOpen") {
            return;
        }
        if self.pending_new_tab_urls.len() >= 4 {
            return;
        }
        if let Some(raw) = msg.pointer("/params/url").and_then(Value::as_str)
            && let Ok(parsed) = validate_and_normalize_url(raw)
        {
            self.pending_new_tab_urls.push(parsed.to_string());
        }
    }

    fn recv_cdp_response(&mut self, id: u64, method: &str) -> Result<Value, CdpError> {
        for _ in 0..MAX_CDP_EVENTS_PER_CALL {
            let raw = self.ws.recv_text().map_err(CdpError::Transport)?;
            let msg: Value = serde_json::from_str(&raw)
                .map_err(|e| CdpError::Transport(format!("Bad CDP JSON: {e}")))?;
            if self.handle_sandbox_cdp_event(&msg)? {
                continue;
            }
            self.handle_window_open_event(&msg);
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
