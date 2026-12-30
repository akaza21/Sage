//! Lazy opt-in OS Chromium/Edge headless CDP session over anonymous pipes (`W1`, `W3`, `W4`, `W5`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub(super) use super::cdp_pipe::CdpError;
use super::cdp_pipe::CdpPipeBus;
use super::chromium_launch::detect_chromium_binary;
use super::media_guard::{AudioGuard, frame_scroll, scrolled};
use super::preview_fallback::LaunchError;
use super::shared_host::SharedBrowserHost;
use super::target_handle::{AdoptedPopupHandle, BrowserTargetHandle, acquire_browser_target};
use super::viewport_hygiene::{
    ArtifactSandboxConfig, PhysicalViewport, emulated_color_scheme_params, sandbox_fetch_command,
    sandbox_init_commands,
};
use super::warm_start::WorkerOutbox;
use crate::mermaid::viewers::ARTIFACT_TOKEN_HEADER;

const NO_PAGE_YET: &str = "Not attached to an active page";
pub(super) const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;
static SCREENCAST_START_COUNT: AtomicU64 = AtomicU64::new(0);

pub(super) fn screencast_start_count() -> u64 {
    SCREENCAST_START_COUNT.load(Ordering::Relaxed)
}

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
    pub dark_mode: bool,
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
    pub(super) display_scale: f64,
    pub(super) device_scale: f64,
    pub(super) mobile: bool,
    pub(super) dark_mode: bool,
    pub(super) screencast_active: bool,
    pub(super) frozen: bool,
    /// The owning pane's `Page.captureScreenshot` RPC counter (`W57-P2-2`).
    pub(super) capture_count: Arc<AtomicU64>,
    pub(super) input_frame_due: Option<Instant>,
    pub(super) last_title_poll: Option<Instant>,
    pub(super) last_title: String,
    pub(super) last_url: String,
    pub(super) last_can_go_back: bool,
    pub(super) last_can_go_forward: bool,
    pub(super) last_is_error_page: bool,
    pub(super) last_error_h1: Option<(String, String)>,
    pub(super) sandbox: Option<ArtifactSandboxConfig>,
    pub(super) ephemeral_profile_fallback: bool,
    pub(super) favicon_found: (String, Arc<AtomicBool>),
    pub(super) favicon_attempts: (u64, u8),
    pub(super) favicon_in_flight: Arc<AtomicBool>,
    popup_rx: Option<mpsc::Receiver<(String, String)>>,
    popup_host: Option<(Arc<SharedBrowserHost>, String)>,
    target_destroyed: Option<Arc<AtomicBool>>,
    pub(super) find_frame_id: Option<String>,
    pub(super) find_world_id: Option<i64>,
    pub(super) console_subscribed: bool,
    pub(super) picker_page: Option<(u64, Option<String>)>,
    pub(super) picker_ask: Option<super::page_picker::PickerAsk>,
    pub(super) pending_console: Vec<(String, String)>,
    pub(super) pending_bridge_msgs: Vec<String>,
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
        pane: WorkerOutbox,
    ) -> Result<Self, String> {
        let bus = target.bus();
        let session_id = target.session_id().to_owned();
        bus.watch_dialogs(&session_id, pane.clone());
        if sandbox.is_none() {
            bus.watch_file_choosers(&session_id, pane);
        }
        let popup_host = target.shared_host_and_target();
        let (popup_rx, target_destroyed) = popup_host
            .as_ref()
            .map(|(h, tid)| {
                (
                    h.register_popup_listener(tid),
                    h.register_target_destroyed_flag(tid),
                )
            })
            .unzip();
        let mut session = Self {
            _target: target,
            bus,
            session_id,
            audio: AudioGuard::new(),
            is_adopted_popup,
            viewport_width: vp.css_width,
            viewport_height: vp.css_height,
            zoom: vp.zoom.clamp(0.5, 2.0),
            display_scale: vp.display_scale.clamp(1.0, 4.0),
            device_scale: vp.device_scale,
            mobile: vp.mobile,
            dark_mode,
            screencast_active: false,
            frozen: false,
            picker_page: None,
            picker_ask: None,
            capture_count: Arc::default(),
            input_frame_due: None,
            last_title_poll: None,
            last_title: String::new(),
            last_url: String::new(),
            last_can_go_back: false,
            last_can_go_forward: false,
            last_is_error_page: false,
            last_error_h1: None,
            sandbox,
            ephemeral_profile_fallback,
            favicon_found: Default::default(),
            favicon_attempts: (0, 0),
            favicon_in_flight: Arc::new(AtomicBool::new(false)),
            popup_rx,
            popup_host,
            target_destroyed,
            find_frame_id: None,
            find_world_id: None,
            console_subscribed: false,
            pending_console: Vec::new(),
            pending_bridge_msgs: Vec::new(),
        };
        session.init_page().map_err(CdpError::into_message)?;
        Ok(session)
    }

    pub(super) fn launch(
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
        sandbox: Option<ArtifactSandboxConfig>,
        persistent_profile_dir: Option<&Path>,
        proxy_socks5_port: Option<u16>,
        pane: WorkerOutbox,
    ) -> Result<Self, LaunchError> {
        let binary = detect_chromium_binary().ok_or(LaunchError::NoBrowserEngine)?;
        let allowed = sandbox.as_ref().map(|cfg| cfg.allowed_url.as_str());
        let allow_audio = sandbox.as_ref().is_some_and(|cfg| cfg.allow_audio);
        let (target, ephemeral) = acquire_browser_target(
            &binary,
            vp.css_width,
            vp.css_height,
            vp.display_scale,
            allowed,
            allow_audio,
            persistent_profile_dir,
            proxy_socks5_port,
        )
        .map_err(LaunchError::Failed)?;
        Self::from_target(target, vp, dark_mode, sandbox, ephemeral, false, pane)
            .map_err(LaunchError::Failed)
    }

    pub(super) fn attach_adopted(
        handle: AdoptedPopupHandle,
        vp: super::warm_start::ViewportSpec,
        dark_mode: bool,
        pane: WorkerOutbox,
    ) -> Result<Self, String> {
        Self::from_target(handle.attach()?, vp, dark_mode, None, false, true, pane)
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
        self.send_cdp(
            "Emulation.setEmulatedMedia",
            emulated_color_scheme_params(self.dark_mode),
        )?;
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
            self.send_cdp_async(
                "Page.setInterceptFileChooserDialog",
                json!({ "enabled": true }),
            )?;
            self.audio
                .install_initial_probe(&self.bus, &self.session_id);
        }
        Ok(())
    }

    pub(super) fn physical_viewport(&self) -> PhysicalViewport {
        PhysicalViewport::from_css_and_scale(
            self.viewport_width,
            self.viewport_height,
            self.device_scale,
        )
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
        self.audio.pending_screencast = None;
        if let Err(err) = self.read_nav_state_timeout(rem()?)
            && err.is_transport()
        {
            return Err(err);
        }
        let (vw, vh) = (self.viewport_width, self.viewport_height);
        let lm = self
            .layout_metrics_timeout(rem()?.min(super::cdp_pipe::PAGE_ANSWER_TIMEOUT))
            .ok();
        let cap_scale = self.physical_viewport().clip_scale();
        let params = lm.map_or_else(
            || json!({ "format": "jpeg", "quality": 90 }),
            |m| json!({ "format": "jpeg", "quality": 90, "clip": { "x": m.page_x, "y": m.page_y, "width": vw, "height": vh, "scale": cap_scale } }),
        );
        let sid = Some(self.session_id.as_str());
        self.capture_count.fetch_add(1, Ordering::Relaxed);
        let shot = self
            .bus
            .send_command_timeout(sid, "Page.captureScreenshot", params, rem()?)
            .map_err(|err| match err {
                CdpError::Command(text) if text.contains(NO_PAGE_YET) => CdpError::Timeout(text),
                err => err,
            })?;
        let captured = lm.map_or(self.audio.last_scroll, |m| (m.page_x, m.page_y));
        let before = std::mem::replace(&mut self.audio.last_scroll, captured);
        let scroll = Some(captured);
        self.drain_and_process_events();
        let waiting = self.audio.pending_screencast.as_ref();
        let changed = waiting
            .and_then(frame_scroll)
            .is_some_and(|at| scrolled(at, captured));
        if changed || scrolled(before, captured) {
            self.audio.pending_screencast = None;
            self.audio.stream_behind_since = Some(Instant::now());
        }
        let b64 = shot["data"].as_str().ok_or_else(|| {
            CdpError::Command("CDP screenshot response missing image data".into())
        })?;
        Ok(self.build_frame_snapshot(super::chromium_nav::decode_capped_jpeg(b64)?, scroll))
    }

    pub(super) fn start_screencast(&mut self) -> Result<(), CdpError> {
        self.ensure_front(true);
        if self.screencast_active {
            return Ok(());
        }
        let vp = self.physical_viewport();
        let params = json!({
            "format": "jpeg", "quality": 90,
            "maxWidth": vp.physical_width, "maxHeight": vp.physical_height, "everyNthFrame": 1,
        });
        let sid = Some(self.session_id.as_str());
        SCREENCAST_START_COUNT.fetch_add(1, Ordering::Relaxed);
        self.bus.send_command_timeout(
            sid,
            "Page.startScreencast",
            params,
            super::cdp_pipe::INPUT_TIMEOUT,
        )?;
        self.screencast_active = true;
        self.audio.stream_behind_since = None;
        Ok(())
    }

    /// W56 (PP2): keeps this visible tab the active WebContents of the shared headless window, so a
    /// popup, probe or other tab cannot occlude its compositor and stall input, captures or picks.
    /// `force` = false only reclaims a foreground lost to a new or closed page target.
    pub(super) fn ensure_front(&self, force: bool) {
        if let Some((host, _)) = &self.popup_host {
            host.bring_to_front(&self.session_id, force);
        } else if force {
            let sid = Some(self.session_id.as_str());
            let _ = self
                .bus
                .send_command_async(sid, "Page.bringToFront", json!({}));
        }
    }

    pub(super) fn stop_screencast(&mut self) -> Result<(), CdpError> {
        self.audio.pending_screencast = None;
        if !self.screencast_active {
            return Ok(());
        }
        self.screencast_active = false;
        self.send_cdp("Page.stopScreencast", json!({})).map(|_| ())
    }

    pub(super) fn drawn_size(&self) -> (u32, u32) {
        let draw = |css: u32| (f64::from(css) * self.zoom).round().max(1.0) as u32;
        (draw(self.viewport_width), draw(self.viewport_height))
    }

    pub(super) fn apply_device_metrics(&mut self) -> Result<(), CdpError> {
        let (drawn_width, drawn_height) = self.drawn_size();
        if let Some((host, tid)) = &self.popup_host {
            host.ensure_window_covers(tid, &self.session_id, drawn_width, drawn_height);
            if self.sandbox.is_none() {
                let ua = host.client_identity().ua_override_for(self.mobile).clone();
                self.send_cdp_async("Emulation.setUserAgentOverride", ua)?;
            }
        }
        let metrics = json!({
            "width": self.viewport_width, "height": self.viewport_height,
            "screenWidth": self.viewport_width, "screenHeight": self.viewport_height,
            "positionX": 0, "positionY": 0,
            "deviceScaleFactor": self.device_scale, "mobile": self.mobile,
            "scale": self.zoom, "dontSetVisibleSize": true,
        });
        self.send_cdp_async("Emulation.setDeviceMetricsOverride", metrics)?;
        self.send_cdp_async(
            "Emulation.setVisibleSize",
            json!({ "width": drawn_width, "height": drawn_height }),
        )?;
        let touch = json!({ "enabled": self.mobile });
        self.send_cdp_async("Emulation.setTouchEmulationEnabled", touch)
    }

    pub(super) fn restart_screencast_if_active(&mut self) {
        self.audio.pending_screencast = None;
        if std::mem::take(&mut self.screencast_active) {
            let sid = Some(self.session_id.as_str());
            let _ = self
                .bus
                .send_command_async(sid, "Page.stopScreencast", json!({}));
        }
    }

    pub(super) fn send_cdp_async(&self, method: &str, params: Value) -> Result<(), CdpError> {
        self.bus
            .send_command_async(Some(&self.session_id), method, params)
    }

    pub(super) fn send_cdp(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.bus
            .send_command(Some(&self.session_id), method, params)
    }
}
