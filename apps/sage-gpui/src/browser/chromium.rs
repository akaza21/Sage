//! Lazy opt-in OS Chromium/Edge headless CDP session over anonymous pipes (`W1`, `W3`, `W4`, `W5`).

use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

pub(super) use super::cdp_pipe::CdpError;
use super::cdp_pipe::CdpPipeBus;
use super::chromium_launch::detect_chromium_binary;
use super::media_guard::AudioGuard;
use super::shared_host::SharedBrowserHost;
use super::target_handle::{AdoptedPopupHandle, BrowserTargetHandle, acquire_browser_target};
use super::viewport_hygiene::{
    ArtifactSandboxConfig, emulated_color_scheme_params, sandbox_fetch_command,
    sandbox_init_commands,
};
use crate::mermaid::viewers::ARTIFACT_TOKEN_HEADER;

pub(super) const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;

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
    pub display_scale: f64,
    pub favicon_png: Option<(String, Vec<u8>)>,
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
    pub(super) bus: Arc<CdpPipeBus>,
    pub(super) session_id: String,
    audio: AudioGuard,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    pub(super) physical_width: u32,
    pub(super) physical_height: u32,
    pub(super) display_scale: f64,
    device_scale: f64,
    mobile: bool,
    dark_mode: bool,
    pub(super) screencast_active: bool,
    pub(super) last_title: String,
    pub(super) last_url: String,
    pub(super) last_can_go_back: bool,
    pub(super) last_can_go_forward: bool,
    pub(super) sandbox: Option<ArtifactSandboxConfig>,
    pub(super) ephemeral_profile_fallback: bool,
    last_favicon_origin: Option<String>,
    popup_rx: Option<mpsc::Receiver<(String, String)>>,
    popup_host: Option<(Arc<SharedBrowserHost>, String)>,
}

impl Drop for ChromiumSession {
    fn drop(&mut self) {
        if let Some((host, tid)) = self.popup_host.take() {
            host.unregister_popup_listener(&tid);
        }
        self.audio.cleanup(&self.bus);
    }
}

impl ChromiumSession {
    fn from_target(
        target: BrowserTargetHandle,
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
        sandbox: Option<ArtifactSandboxConfig>,
        ephemeral_profile_fallback: bool,
    ) -> Result<Self, String> {
        let bus = target.bus();
        let session_id = target.session_id().to_owned();
        let popup_host = target.shared_host_and_target();
        let popup_rx = popup_host
            .as_ref()
            .map(|(h, tid)| h.register_popup_listener(tid));
        let mut session = Self {
            _target: target,
            bus,
            session_id,
            audio: AudioGuard::new(),
            viewport_width: vp.css_width,
            viewport_height: vp.css_height,
            physical_width: vp.physical_width,
            physical_height: vp.physical_height,
            display_scale: vp.display_scale,
            device_scale: vp.device_scale,
            mobile: vp.mobile,
            dark_mode,
            screencast_active: false,
            last_title: String::new(),
            last_url: String::new(),
            last_can_go_back: false,
            last_can_go_forward: false,
            sandbox,
            ephemeral_profile_fallback,
            last_favicon_origin: None,
            popup_rx,
            popup_host,
        };
        session.init_page().map_err(CdpError::into_message)?;
        Ok(session)
    }

    pub(super) fn launch(
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
        sandbox: Option<ArtifactSandboxConfig>,
        persistent_profile_dir: Option<&Path>,
    ) -> Result<Self, String> {
        let binary = detect_chromium_binary().ok_or_else(|| {
            "No Chromium, Chrome, or Edge binary found on this machine.".to_owned()
        })?;
        let (target, ephemeral_profile_fallback) = acquire_browser_target(
            &binary,
            vp.css_width,
            vp.css_height,
            sandbox.as_ref().map(|cfg| cfg.allowed_url.as_str()),
            persistent_profile_dir,
        )?;
        Self::from_target(target, vp, dark_mode, sandbox, ephemeral_profile_fallback)
    }

    pub(super) fn attach_adopted(
        handle: AdoptedPopupHandle,
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
    ) -> Result<Self, String> {
        let target = handle.attach()?;
        Self::from_target(target, vp, dark_mode, None, false)
    }

    pub(super) fn drain_adopted_popups(&mut self) -> Vec<AdoptedPopupHandle> {
        let (Some(rx), Some((host, _))) = (&self.popup_rx, &self.popup_host) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while out.len() < 4 {
            match rx.try_recv() {
                Ok((target_id, initial_url)) => out.push(AdoptedPopupHandle {
                    host: Arc::clone(host),
                    target_id,
                    initial_url,
                }),
                Err(_) => break,
            }
        }
        out
    }

    fn init_page(&mut self) -> Result<(), CdpError> {
        self.send_cdp("Page.enable", json!({}))?;
        self.apply_device_metrics()?;
        self.apply_color_scheme()?;
        if let Some(cfg) = self.sandbox.clone() {
            let intercept_cfg = cfg.clone();
            self.bus.set_session_interceptor(
                &self.session_id,
                Arc::new(move |msg| sandbox_fetch_command(&intercept_cfg, msg)),
            );
            for (method, params) in sandbox_init_commands(&cfg, ARTIFACT_TOKEN_HEADER) {
                self.send_cdp(method, params)?;
            }
        } else {
            let _ = self.send_cdp(
                "Target.setAutoAttach",
                json!({
                    "autoAttach": true,
                    "waitForDebuggerOnStart": false,
                    "flatten": true,
                }),
            );
        }
        Ok(())
    }

    pub(super) fn set_viewport(
        &mut self,
        vp: super::warm_start::ViewportSpec,
    ) -> Result<FrameSnapshot, CdpError> {
        self.viewport_width = vp.css_width.clamp(240, 2560);
        self.viewport_height = vp.css_height.clamp(240, 2560);
        self.physical_width = vp.physical_width.clamp(240, 4096);
        self.physical_height = vp.physical_height.clamp(240, 4096);
        self.display_scale = vp.display_scale.clamp(1.0, 4.0);
        self.device_scale = vp.device_scale.clamp(0.5, 4.0);
        self.mobile = vp.mobile;
        self.apply_device_metrics()?;
        if self.screencast_active {
            let _ = self.stop_screencast();
            let _ = self.start_screencast();
        }
        thread::sleep(Duration::from_millis(80));
        self.capture_frame()
    }

    pub(super) fn capture_frame(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.drain_and_process_events();
        let (title, url, can_go_back, can_go_forward) = self.read_nav_state()?;
        // EE5: JPEG quality 90 at physical pixel resolution keeps HiDPI text crisp well under 16 MiB.
        let shot = self.send_cdp(
            "Page.captureScreenshot",
            json!({ "format": "jpeg", "quality": 90 }),
        )?;
        let b64 = shot["data"].as_str().ok_or_else(|| {
            CdpError::Command("CDP screenshot response missing image data".into())
        })?;
        let image_bytes = STANDARD
            .decode(b64)
            .map_err(|e| CdpError::Command(format!("Failed to decode screenshot JPEG: {e}")))?;
        if image_bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(CdpError::Command(
                "Captured screenshot exceeds 16 MiB cap".into(),
            ));
        }
        let favicon_png = self.maybe_capture_favicon(&url);
        Ok(FrameSnapshot {
            image_bytes,
            is_jpeg: true,
            title,
            url,
            can_go_back,
            can_go_forward,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
            display_scale: self.display_scale,
            favicon_png,
        })
    }

    fn maybe_capture_favicon(&mut self, url: &str) -> Option<(String, Vec<u8>)> {
        if self.sandbox.is_some() {
            return None;
        }
        let origin = super::clear_data::origin_of_url(url)?;
        if self.last_favicon_origin.as_deref() == Some(origin.as_str()) {
            return None;
        }
        self.last_favicon_origin = Some(origin.clone());
        let res = self
            .send_cdp(
                "Runtime.evaluate",
                json!({
                    "expression": super::favicons::FAVICON_CAPTURE_JS,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            )
            .ok()?;
        let data_url = res.pointer("/result/value").and_then(Value::as_str)?;
        let png = super::favicons::decode_admitted_favicon_data_url(data_url)?;
        Some((origin, png))
    }

    pub(super) fn start_screencast(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 90,
                "maxWidth": self.physical_width,
                "maxHeight": self.physical_height,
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

    pub(super) fn handle_session_event(&mut self, msg: &Value) -> Result<(), CdpError> {
        self.audio
            .handle_event(&self.bus, self.sandbox.is_some(), msg);
        Ok(())
    }

    pub(super) fn drain_and_process_events(&mut self) {
        self.audio
            .drain_events(&self.bus, &self.session_id, self.sandbox.is_some());
    }

    pub(super) fn drain_new_tab_urls(&mut self) -> Vec<String> {
        self.audio.drain_new_tab_urls()
    }

    pub(super) fn set_frozen(&mut self, frozen: bool) -> Result<(), CdpError> {
        if frozen {
            let _ = self.stop_screencast();
            let _ = self.send_cdp("Page.setWebLifecycleState", json!({ "state": "frozen" }));
        } else {
            self.drain_and_process_events();
            let _ = self.send_cdp("Page.setWebLifecycleState", json!({ "state": "active" }));
        }
        Ok(())
    }

    pub(super) fn set_muted(&mut self, muted: bool) -> Result<(), CdpError> {
        self.audio
            .set_muted(&self.bus, &self.session_id, self.sandbox.is_some(), muted)
    }

    pub(super) fn poll_media_audible(&mut self) -> Result<bool, CdpError> {
        self.audio
            .poll_audible(&self.bus, &self.session_id, self.sandbox.is_some())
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
        self.bus.send_sensitive_command(id, method, payload)
    }

    pub(super) fn ack_screencast_frame(&mut self, frame_session_id: i64) -> Result<(), CdpError> {
        self.bus.send_command_async(
            Some(&self.session_id),
            "Page.screencastFrameAck",
            json!({ "sessionId": frame_session_id }),
        )
    }

    pub(super) fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.bus
            .send_command(Some(&self.session_id), method, params)
    }
}
