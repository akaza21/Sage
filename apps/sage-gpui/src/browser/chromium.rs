//! Lazy opt-in OS Chromium/Edge headless CDP session over anonymous pipes (`W1`, `W3`, `W4`, `W5`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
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
use super::preview_fallback::LaunchError;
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
    pub is_error_page: bool,
}

pub(super) struct ChromiumSession {
    _target: BrowserTargetHandle,
    pub(super) bus: Arc<CdpPipeBus>,
    pub(super) session_id: String,
    pub(super) audio: AudioGuard,
    is_adopted_popup: bool,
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
    pub(super) last_is_error_page: bool,
    pub(super) last_error_h1: Option<(String, String)>,
    pub(super) sandbox: Option<ArtifactSandboxConfig>,
    pub(super) ephemeral_profile_fallback: bool,
    pub(super) last_favicon_origin: Option<String>,
    pub(super) favicon_attempts: Option<(String, u8)>,
    pub(super) favicon_in_flight: Arc<AtomicBool>,
    popup_rx: Option<mpsc::Receiver<(String, String)>>,
    popup_host: Option<(Arc<SharedBrowserHost>, String)>,
    target_destroyed: Option<Arc<AtomicBool>>,
    pub(super) find_frame_id: Option<String>,
    pub(super) find_world_id: Option<i64>,
    pub(super) console_subscribed: bool,
    pub(super) pending_console: Vec<(String, String)>,
    pub(super) ua_override_params: Option<Value>,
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
        is_adopted_popup: bool,
    ) -> Result<Self, String> {
        let bus = target.bus();
        let session_id = target.session_id().to_owned();
        let popup_host = target.shared_host_and_target();
        let popup_rx = popup_host
            .as_ref()
            .map(|(h, tid)| h.register_popup_listener(tid));
        let target_destroyed = popup_host
            .as_ref()
            .map(|(h, tid)| h.register_target_destroyed_flag(tid));
        let mut session = Self {
            _target: target,
            bus,
            session_id,
            audio: AudioGuard::new(),
            is_adopted_popup,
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
            last_is_error_page: false,
            last_error_h1: None,
            sandbox,
            ephemeral_profile_fallback,
            last_favicon_origin: None,
            favicon_attempts: None,
            favicon_in_flight: Arc::new(AtomicBool::new(false)),
            popup_rx,
            popup_host,
            target_destroyed,
            find_frame_id: None,
            find_world_id: None,
            console_subscribed: false,
            pending_console: Vec::new(),
            ua_override_params: None,
        };
        session.init_page().map_err(CdpError::into_message)?;
        Ok(session)
    }

    pub(super) fn launch(
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
        sandbox: Option<ArtifactSandboxConfig>,
        persistent_profile_dir: Option<&Path>,
    ) -> Result<Self, LaunchError> {
        let binary = detect_chromium_binary().ok_or(LaunchError::NoBrowserEngine)?;
        let (target, ephemeral_profile_fallback) = acquire_browser_target(
            &binary,
            vp.css_width,
            vp.css_height,
            sandbox.as_ref().map(|cfg| cfg.allowed_url.as_str()),
            persistent_profile_dir,
        )
        .map_err(LaunchError::Failed)?;
        Self::from_target(
            target,
            vp,
            dark_mode,
            sandbox,
            ephemeral_profile_fallback,
            false,
        )
        .map_err(LaunchError::Failed)
    }

    pub(super) fn attach_adopted(
        handle: AdoptedPopupHandle,
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
    ) -> Result<Self, String> {
        Self::from_target(handle.attach()?, vp, dark_mode, None, false, true)
    }

    pub(super) fn drain_adopted_popups(&mut self) -> Vec<AdoptedPopupHandle> {
        let (Some(rx), Some((host, _))) = (&self.popup_rx, &self.popup_host) else {
            return Vec::new();
        };
        std::iter::from_fn(|| rx.try_recv().ok())
            .take(4)
            .map(|(tid, url)| AdoptedPopupHandle::new(Arc::clone(host), tid, url))
            .collect()
    }

    pub(super) fn target_closed_by_page(&self) -> bool {
        // P3-14: only close the tab automatically for adopted popups (`window.close()`), never
        // for normal shared tabs whose target could close on browser crash/restart.
        self.is_adopted_popup
            && self
                .target_destroyed
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Acquire))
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
            self.apply_normal_chrome_user_agent();
            let _ = self.send_cdp(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
            );
            self.audio
                .install_initial_probe(&self.bus, &self.session_id);
        }
        Ok(())
    }

    pub(super) fn set_viewport(
        &mut self,
        vp: super::warm_start::ViewportSpec,
    ) -> Result<FrameSnapshot, CdpError> {
        self.apply_viewport_metrics_only(vp)?;
        thread::sleep(Duration::from_millis(80));
        self.capture_frame()
    }

    pub(super) fn apply_viewport_metrics_only(
        &mut self,
        vp: super::warm_start::ViewportSpec,
    ) -> Result<(), CdpError> {
        // P3-1: match `compute_physical_browser_viewport` 4096 ceiling so 50% zoom fills wide panes.
        self.viewport_width = vp.css_width.clamp(240, 4096);
        self.viewport_height = vp.css_height.clamp(240, 4096);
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
        Ok(())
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
            is_error_page: self.last_is_error_page,
        })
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
        apply_ua_to_child_session(&self.bus, self.ua_override_params.as_ref(), msg);
        self.record_console_event_if_subscribed(msg);
        self.audio
            .handle_event(&self.bus, self.sandbox.is_some(), msg);
        Ok(())
    }

    pub(super) fn drain_and_process_events(&mut self) {
        let (sub, pending, bus, ua) = (
            self.console_subscribed && self.sandbox.is_none(),
            &mut self.pending_console,
            &self.bus,
            self.ua_override_params.as_ref(),
        );
        self.audio
            .drain_events_with(bus, &self.session_id, self.sandbox.is_some(), |msg| {
                apply_ua_to_child_session(bus, ua, msg);
                if sub {
                    super::console_drawer::push_pending_cdp_console(pending, msg);
                }
            });
    }

    pub(super) fn take_nav_meta_update(&mut self) -> Option<(String, String, bool, bool, bool)> {
        self.drain_and_process_events();
        if !std::mem::take(&mut self.audio.nav_meta_dirty) {
            return None;
        }
        let (title, url, back, fwd) = self.read_nav_state().ok()?;
        Some((title, url, back, fwd, self.last_is_error_page))
    }

    pub(super) fn take_pending_favicon_url(&mut self) -> Option<String> {
        self.drain_and_process_events();
        self.audio.favicon_pending_url.take()
    }

    pub(super) fn take_main_frame_loading(&mut self) -> Option<bool> {
        self.audio.main_frame_loading.take()
    }

    pub(super) fn set_frozen(&mut self, frozen: bool) -> Result<(), CdpError> {
        if frozen {
            let _ = self.stop_screencast();
        } else {
            self.drain_and_process_events();
        }
        let _ = self.send_cdp(
            "Page.setWebLifecycleState",
            json!({ "state": if frozen { "frozen" } else { "active" } }),
        );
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
        Ok(self.send_cdp(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?["result"]["value"]
            .clone())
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

fn apply_ua_to_child_session(bus: &CdpPipeBus, ua_params: Option<&Value>, msg: &Value) {
    if let Some(params) = ua_params
        && msg["method"].as_str() == Some("Target.attachedToTarget")
        && let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_str)
    {
        let _ = bus.send_command_async(Some(sid), "Emulation.setUserAgentOverride", params.clone());
    }
}
