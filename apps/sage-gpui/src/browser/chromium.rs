//! Lazy opt-in OS Chromium/Edge headless CDP session over anonymous pipes (`W1`, `W3`, `W4`, `W5`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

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
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub draw_width: f32,
    pub draw_height: f32,
    pub is_error_page: bool,
    pub same_document: bool,
    pub scroll_offset: Option<(f64, f64)>,
    pub nav_gen: u64,
}

pub(super) struct ChromiumSession {
    _target: BrowserTargetHandle,
    pub(super) bus: Arc<CdpPipeBus>,
    pub(super) session_id: String,
    pub(super) audio: AudioGuard,
    is_adopted_popup: bool,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    pub(super) zoom: f64,
    pub(super) device_scale: f64,
    mobile: bool,
    dark_mode: bool,
    pub(super) screencast_active: bool,
    last_title_poll: Option<Instant>,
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
            zoom: vp.zoom.clamp(0.5, 2.0),
            device_scale: vp.device_scale,
            mobile: vp.mobile,
            dark_mode,
            screencast_active: false,
            last_title_poll: None,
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
            // W54: omit `filter` on page-level Target.setAutoAttach so Chromium always attaches
            // Dedicated Workers paused (`waitingForDebugger: true`) before their first fetch.
            let _ = self.send_cdp(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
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
        self.viewport_width = vp.css_width.clamp(240, 4096);
        self.viewport_height = vp.css_height.clamp(240, 4096);
        self.zoom = vp.zoom.clamp(0.5, 2.0);
        self.device_scale = vp.device_scale.clamp(0.5, 4.0);
        self.mobile = vp.mobile;
        self.apply_device_metrics()?;
        thread::sleep(Duration::from_millis(80));
        let snap = self.capture_frame()?;
        self.restart_screencast_if_active();
        Ok(snap)
    }

    pub(super) fn capture_frame(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.capture_frame_with_timeout(super::cdp_pipe::IO_TIMEOUT)
    }

    pub(super) fn capture_frame_with_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<FrameSnapshot, CdpError> {
        // W54-P3-3: share one deadline across all capture RPCs and stamp the exact clip origin.
        let deadline = Instant::now() + timeout;
        let rem = || {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| CdpError::Timeout("Browser capture timed out".into()))
        };
        self.drain_and_process_events();
        let _ = self.read_nav_state_timeout(rem()?)?;
        let (vw, vh) = (self.viewport_width, self.viewport_height);
        let lm = self.layout_metrics_timeout(rem()?).ok();
        let (cap_scale, _, _) = capped_frame_dims(vw, vh, self.device_scale);
        let params = match lm {
            Some(m) => json!({
                "format": "jpeg", "quality": 90,
                "clip": { "x": m.page_x, "y": m.page_y, "width": vw, "height": vh, "scale": cap_scale },
            }),
            None => json!({ "format": "jpeg", "quality": 90 }),
        };
        let shot = self.bus.send_command_timeout(
            Some(&self.session_id),
            "Page.captureScreenshot",
            params,
            rem()?,
        )?;
        let scroll = lm.map(|m| (m.page_x, m.page_y));
        if let Some(s) = scroll {
            self.audio.last_scroll = s;
        }
        // W54-P3-2: drain pre-capture screencast frames so none paint out of order after capture.
        self.drain_and_process_events();
        self.audio.pending_screencast = None;
        let b64 = shot["data"].as_str().ok_or_else(|| {
            CdpError::Command("CDP screenshot response missing image data".into())
        })?;
        Ok(self.build_frame_snapshot(super::chromium_nav::decode_capped_jpeg(b64)?, scroll))
    }

    pub(super) fn start_screencast(&mut self) -> Result<(), CdpError> {
        let (_, max_w, max_h) =
            capped_frame_dims(self.viewport_width, self.viewport_height, self.device_scale);
        self.bus.send_command_timeout(
            Some(&self.session_id),
            "Page.startScreencast",
            json!({
                "format": "jpeg", "quality": 90,
                "maxWidth": max_w, "maxHeight": max_h, "everyNthFrame": 1,
            }),
            super::cdp_pipe::INPUT_TIMEOUT,
        )?;
        self.screencast_active = true;
        Ok(())
    }

    pub(super) fn stop_screencast(&mut self) -> Result<(), CdpError> {
        self.audio.pending_screencast = None;
        if !self.screencast_active {
            return Ok(());
        }
        self.screencast_active = false;
        self.send_cdp("Page.stopScreencast", json!({})).map(|_| ())
    }

    fn apply_color_scheme(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Emulation.setEmulatedMedia",
            emulated_color_scheme_params(self.dark_mode),
        )
        .map(|_| ())
    }

    pub(super) fn set_color_scheme(&mut self, dark_mode: bool) -> Result<FrameSnapshot, CdpError> {
        self.dark_mode = dark_mode;
        self.apply_color_scheme()?;
        thread::sleep(Duration::from_millis(40));
        self.capture_frame()
    }

    fn apply_device_metrics(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": self.viewport_width, "height": self.viewport_height,
                "screenWidth": self.viewport_width, "screenHeight": self.viewport_height,
                "deviceScaleFactor": self.device_scale, "mobile": self.mobile,
            }),
        )
        .map(|_| ())
    }

    pub(super) fn handle_session_event(&mut self, msg: &Value) {
        self.record_console_event_if_subscribed(msg);
        self.audio
            .handle_event(&self.bus, self.sandbox.is_some(), msg);
    }

    pub(super) fn drain_and_process_events(&mut self) {
        let (sub, pending, bus) = (
            self.console_subscribed && self.sandbox.is_none(),
            &mut self.pending_console,
            &self.bus,
        );
        self.audio
            .drain_events_with(bus, &self.session_id, self.sandbox.is_some(), |msg| {
                if sub {
                    super::console_drawer::push_pending_cdp_console(pending, msg);
                }
            });
    }

    pub(super) fn take_nav_meta_update(&mut self) -> Option<(String, String, bool, bool, bool)> {
        self.drain_and_process_events();
        let nav_dirty = self.audio.nav_meta_dirty;
        let title_due = self.audio.title_dirty
            && self
                .last_title_poll
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(100));
        if !nav_dirty && !title_due {
            return None;
        }
        if !nav_dirty {
            self.last_title_poll = Some(Instant::now());
        }
        let prev = (
            self.last_title.clone(),
            self.last_url.clone(),
            self.last_can_go_back,
            self.last_can_go_forward,
            self.last_is_error_page,
        );
        let (title, url, back, fwd) = self
            .read_nav_state_timeout(super::cdp_pipe::INPUT_TIMEOUT)
            .ok()?;
        let next = (title, url, back, fwd, self.last_is_error_page);
        (next != prev).then_some(next)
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

    pub(super) fn eval_value(&mut self, expression: &str) -> Result<Value, CdpError> {
        let params = json!({ "expression": expression, "returnByValue": true });
        Ok(self.send_cdp("Runtime.evaluate", params)?["result"]["value"].clone())
    }

    pub(super) fn restart_screencast_if_active(&mut self) {
        self.audio.pending_screencast = None;
        if self.screencast_active {
            self.screencast_active = false;
            let _ = self.bus.send_command_async(
                Some(&self.session_id),
                "Page.stopScreencast",
                json!({}),
            );
        }
    }

    pub(super) fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.bus
            .send_command(Some(&self.session_id), method, params)
    }
}

fn capped_frame_dims(vw: u32, vh: u32, dsf: f64) -> (f64, u32, u32) {
    let raw_w = f64::from(vw.max(1)) * dsf;
    let raw_h = f64::from(vh.max(1)) * dsf;
    let cap = (4096.0 / raw_w.max(raw_h)).min(1.0);
    (
        cap,
        (raw_w * cap).round().clamp(240.0, 4096.0) as u32,
        (raw_h * cap).round().clamp(240.0, 4096.0) as u32,
    )
}
