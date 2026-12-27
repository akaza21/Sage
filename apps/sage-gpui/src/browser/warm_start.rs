//! Worker command/batch types and device viewport presets for `BrowserPane` (`P3-8`).
//! All tab lifecycle transitions (freeze, unload, wake, crash recovery) are owned solely by
//! `BrowserTabLifecycle`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::SvgRenderer;
use sage_core::sync::lock;
use sage_host_protocol::id::{HostId, HostInstanceId};

use super::LiveFrame;
use super::cdp_input::KeyInputSpec;
use super::dom_scripts::AutofillOutcome;
use super::preview_fallback::BrowserNavError;
use super::target_handle::AdoptedPopupHandle;
use super::viewport_hygiene::{ArtifactSandboxConfig, SandboxAnnotationMark};

#[derive(Default)]
pub(super) enum EngineSurface {
    #[default]
    Idle,
    /// Brand-new tab waiting for its first painted frame (`EE1`): plain page background only.
    BlankPage,
    /// Cached compressed JPEG snapshot painted on frame 1 while Chromium wakes (`T1.2`).
    Snapshot(super::snapshot_cache::CachedSnapshotFrame),
    /// Frozen tab whose BGRA `RenderImage` has been evicted from RAM/GPU atlas (`T1.2`).
    FrozenEvicted,
    Live(LiveFrame),
    Error(BrowserNavError),
}

impl EngineSurface {
    pub(super) fn is_painted(&self) -> bool {
        matches!(self, Self::Live(_) | Self::Snapshot(_))
    }

    pub(super) fn is_waking_or_blank(&self) -> bool {
        matches!(self, Self::BlankPage | Self::Snapshot(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ViewportSpec {
    pub css_width: u32,
    pub css_height: u32,
    pub device_scale: f64,
    pub display_scale: f64,
    pub zoom: f64,
    pub mobile: bool,
}

pub(super) struct WorkerLaunch {
    pub id: u64,
    pub seq: u64,
    pub mode: StartMode,
    pub viewport: ViewportSpec,
    pub dark_mode: bool,
    pub visible: bool,
    pub sandbox: Option<ArtifactSandboxConfig>,
    pub persistent_profile_dir: Option<PathBuf>,
    pub proxy_socks5_port: Option<u16>,
    pub svg: SvgRenderer,
    /// The owning pane's `Page.captureScreenshot` RPC counter (`W57-P2-2`).
    pub capture_count: Arc<AtomicU64>,
}

#[derive(Default, Clone)]
pub(super) struct TabIsolationState {
    pub host_id: HostId,
    pub agent_controlled: bool,
    pub remote_host_id: Option<String>,
    pub proxy_socks5_port: Option<u16>,
}

impl TabIsolationState {
    fn is_empty(&self) -> bool {
        !self.agent_controlled
            && !self.host_id.is_remote()
            && self.remote_host_id.is_none()
            && self.proxy_socks5_port.is_none()
    }
}

static TAB_ISOLATION: OnceLock<Mutex<HashMap<u64, TabIsolationState>>> = OnceLock::new();

fn tab_isolation_map() -> &'static Mutex<HashMap<u64, TabIsolationState>> {
    TAB_ISOLATION.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn set_tab_host_context(tab_id: u64, host_id: HostId, agent_controlled: bool) {
    let mut map = super::cdp_wire::lock(tab_isolation_map());
    let entry = map.entry(tab_id).or_default();
    let prev_host = entry.host_id;
    entry.host_id = host_id;
    entry.agent_controlled = agent_controlled;
    match host_id {
        HostId::Local => {
            entry.remote_host_id = None;
            entry.proxy_socks5_port = None;
        }
        HostId::Remote(iid) => {
            entry.remote_host_id = Some(iid.to_string());
            if prev_host != host_id {
                entry.proxy_socks5_port = None;
            }
        }
    }
    if entry.is_empty() {
        map.remove(&tab_id);
    }
}

pub(super) fn set_tab_agent_controlled(tab_id: u64, agent_controlled: bool) {
    let mut map = super::cdp_wire::lock(tab_isolation_map());
    let entry = map.entry(tab_id).or_default();
    entry.agent_controlled = agent_controlled;
    if entry.is_empty() {
        map.remove(&tab_id);
    }
}

pub(super) fn set_tab_remote_proxy(
    tab_id: u64,
    remote_host_id: Option<String>,
    proxy_socks5_port: Option<u16>,
) {
    let mut map = super::cdp_wire::lock(tab_isolation_map());
    let entry = map.entry(tab_id).or_default();
    if let Some(ref raw) = remote_host_id
        && let Ok(iid) = HostInstanceId::parse(raw)
    {
        entry.host_id = HostId::Remote(iid);
    } else if remote_host_id.is_none() {
        entry.host_id = HostId::Local;
    }
    entry.remote_host_id = remote_host_id;
    entry.proxy_socks5_port = proxy_socks5_port;
    if entry.is_empty() {
        map.remove(&tab_id);
    }
}

pub(crate) fn clear_remote_host_proxy_ports(instance_id: HostInstanceId) {
    let target = HostId::Remote(instance_id);
    let mut map = super::cdp_wire::lock(tab_isolation_map());
    for entry in map.values_mut() {
        if entry.host_id == target {
            entry.proxy_socks5_port = None;
        }
    }
}

pub(super) fn get_tab_isolation(tab_id: u64) -> TabIsolationState {
    super::cdp_wire::lock(tab_isolation_map())
        .get(&tab_id)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn is_tab_isolation_blocked(tab_id: u64) -> bool {
    super::cdp_wire::lock(tab_isolation_map())
        .get(&tab_id)
        .is_some_and(|s| {
            s.agent_controlled
                || s.host_id.is_remote()
                || s.remote_host_id.is_some()
                || s.proxy_socks5_port.is_some()
        })
}

impl super::BrowserPane {
    pub fn set_agent_controlled(&mut self, agent_controlled: bool, cx: &mut gpui::Context<Self>) {
        if let Some(tab_id) = self.browser_tab_id {
            set_tab_agent_controlled(tab_id, agent_controlled);
        }
        if self.is_autofill_blocked(cx) {
            self.clear_autofill_state();
        }
        cx.notify();
    }

    pub fn set_remote_proxy_session(
        &mut self,
        remote_host_id: Option<String>,
        proxy_socks5_port: Option<u16>,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(tab_id) = self.browser_tab_id {
            set_tab_remote_proxy(tab_id, remote_host_id, proxy_socks5_port);
        }
        if self.is_autofill_blocked(cx) {
            self.clear_autofill_state();
        }
        cx.notify();
    }

    pub fn is_autofill_blocked(&self, cx: &gpui::App) -> bool {
        self.mode.is_artifact_sandbox()
            || self.ntp.host_id.is_remote()
            || self.state.read(cx).active_host_id().is_remote()
            || self
                .worker
                .as_ref()
                .is_some_and(|w| w.proxy_socks5_port().is_some())
            || self.browser_tab_id.is_some_and(is_tab_isolation_blocked)
    }

    pub fn can_autofill(&self) -> bool {
        !self.mode.is_artifact_sandbox()
            && !self.ntp.host_id.is_remote()
            && self.is_live()
            && self.current_autofill_origin().is_some()
            && !self
                .worker
                .as_ref()
                .is_some_and(|w| w.proxy_socks5_port().is_some())
            && !self.browser_tab_id.is_some_and(is_tab_isolation_blocked)
    }

    pub(super) fn measured_container_px(&self) -> Option<(f32, f32)> {
        self.frame_bounds
            .get()
            .or_else(|| self.surface_bounds.get())
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    pub(super) fn effective_viewport(&self) -> ViewportSpec {
        let vp = super::viewport_hygiene::compute_physical_browser_viewport(
            self.viewport == DeviceViewport::Desktop,
            self.viewport.dimensions(self.rotated),
            self.measured_container_px(),
            self.zoom_pct,
            self.display_scale,
        );
        ViewportSpec {
            css_width: vp.css_width,
            css_height: vp.css_height,
            device_scale: vp.device_scale,
            display_scale: vp.display_scale,
            zoom: vp.zoom,
            mobile: self.viewport.is_mobile(),
        }
    }

    pub fn autofill_has_saved(&self) -> bool {
        self.autofill_has_saved
    }

    pub fn autofill_is_open(&self) -> bool {
        self.autofill_open
    }
}

/// Why the host asked for the page selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SelectionIntent {
    /// `Ctrl+C` / `Cmd+C`: copy the selection to the OS clipboard.
    Copy,
    /// Pointer release at this window position: offer the annotate popover there.
    Annotate {
        anchor: gpui::Point<gpui::Pixels>,
        press: u64,
    },
}

pub(super) enum WorkerCommand {
    Navigate(String),
    CaptureFrame,
    GoBack,
    GoForward,
    ListNavHistory {
        forward: bool,
    },
    GoToHistoryEntry(i64),
    PageContextHitTest {
        x: f64,
        y: f64,
        local_pos: (f32, f32),
    },
    Reload,
    StopLoading,
    SetViewport(ViewportSpec),
    SetColorScheme(bool),
    Pointer {
        kind: &'static str,
        x: f64,
        y: f64,
        click_count: u32,
        capture: bool,
    },
    SaveLinkAs(String),
    OpenLinkAt(f64, f64),
    Key(KeyInputSpec),
    InsertText(String),
    ReadSelection(SelectionIntent),
    SyncSandboxMarks(Vec<SandboxAnnotationMark>),
    Find {
        query: String,
        step: i32,
    },
    ClearFind,
    CommentHover(f64, f64),
    CommentPickElement {
        x: f64,
        y: f64,
        tab_id: String,
    },
    CommentPickArea {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        tab_id: String,
    },
    SetConsoleSubscribed(bool),
    SetScreencast(bool),
    SetFrozen(bool),
    SetMuted(bool),
    Autofill {
        expected_origin: String,
        username: String,
        password: sage_browser::PasswordSecret,
        reply: tokio::sync::oneshot::Sender<Result<AutofillOutcome, String>>,
    },
}

pub(super) enum StartMode {
    Navigate(String),
    WarmStandby,
    AdoptPopup(AdoptedPopupHandle),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum DeviceViewport {
    #[default]
    Desktop,
    Tablet,
    Mobile,
}

impl DeviceViewport {
    pub(super) const ALL: [Self; 3] = [Self::Desktop, Self::Tablet, Self::Mobile];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Desktop => "browser-vp-desktop",
            Self::Tablet => "browser-vp-tablet",
            Self::Mobile => "browser-vp-mobile",
        }
    }

    pub(super) const fn dimensions(self, rotated: bool) -> (u32, u32) {
        let (w, h) = match self {
            Self::Desktop => (1024, 720),
            Self::Tablet => (768, 1024),
            Self::Mobile => (390, 844),
        };
        if rotated { (h, w) } else { (w, h) }
    }

    pub(super) const fn is_mobile(self) -> bool {
        matches!(self, Self::Mobile)
    }

    pub(super) const fn max_width_px(self, rotated: bool) -> Option<f32> {
        match self {
            Self::Desktop => None,
            Self::Tablet | Self::Mobile => Some(self.dimensions(rotated).0 as f32),
        }
    }
}

#[derive(Default)]
pub(super) struct WorkerBatch {
    pub frame: Option<(u64, super::LiveFrame)>,
    pub nav_meta: Option<(String, String, bool, bool, bool)>,
    pub main_frame_loading: Option<bool>,
    pub favicon: Option<(String, Vec<u8>)>,
    pub nav_error: Option<(u64, BrowserNavError)>,
    pub download_nav: Option<u64>,
    pub find: Option<(u64, super::find_in_page::FindResult)>,
    pub comment_hover: Option<Option<(f64, f64, f64, f64)>>,
    pub comment_pick: Option<(u64, Result<super::comment::CommentPickResult, String>)>,
    pub nav_history: Option<super::context_menu::NavHistoryMenu>,
    pub page_context_hit: Option<((f32, f32), super::context_menu::PageContextHit)>,
    pub sandbox_selections: Vec<(SelectionIntent, String)>,
    pub console_events: Vec<(String, String)>,
    pub downloads_rev: Option<u64>,
    pub new_tab_urls: Vec<String>,
    pub adopted_popups: Vec<AdoptedPopupHandle>,
    pub audible: Option<bool>,
    pub ephemeral_profile_warning: bool,
    pub error: Option<(u64, String, bool, bool)>,
    pub page_closed_tab: bool,
    pub warm_ready: bool,
    pub page_dialog: Option<Option<super::page_dialog::PageDialog>>,
    pub closed: bool,
    dirty: bool,
}

#[derive(Clone)]
pub(super) struct WorkerOutbox(
    std::sync::Arc<std::sync::Mutex<WorkerBatch>>,
    std::sync::Arc<tokio::sync::Notify>,
);

impl WorkerOutbox {
    pub(super) fn new() -> Self {
        Self(
            std::sync::Arc::new(std::sync::Mutex::default()),
            std::sync::Arc::new(tokio::sync::Notify::new()),
        )
    }

    pub(super) fn push(&self, f: impl FnOnce(&mut WorkerBatch)) {
        let mut g = lock(&self.0);
        f(&mut g);
        g.dirty = true;
        drop(g);
        self.1.notify_one();
    }

    pub(super) fn mark_closed(&self) {
        lock(&self.0).closed = true;
        self.1.notify_one();
    }

    pub(super) fn is_closed(&self) -> bool {
        lock(&self.0).closed
    }

    pub(super) async fn recv(&self) -> Option<WorkerBatch> {
        loop {
            let b = {
                let mut g = lock(&self.0);
                let taken = std::mem::take(&mut *g);
                g.closed = taken.closed;
                taken
            };
            if b.dirty {
                return Some(b);
            }
            if b.closed {
                return None;
            }
            self.1.notified().await;
        }
    }
}
