//! Worker command/batch types and device viewport presets for `BrowserPane` (`P3-8`).
//! All tab lifecycle transitions (freeze, unload, wake, crash recovery) are owned solely by
//! `BrowserTabLifecycle`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use gpui::SvgRenderer;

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
    pub svg: SvgRenderer,
    /// The owning pane's `Page.captureScreenshot` RPC counter (`W57-P2-2`).
    pub capture_count: Arc<AtomicU64>,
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
    pub closed: bool,
    dirty: bool,
}

impl WorkerBatch {
    pub(super) fn put_frame(
        &mut self,
        seq: u64,
        decoded: Result<LiveFrame, String>,
        is_navigation: bool,
    ) {
        match decoded {
            // The batch holds one frame. A screencast tick (seq 0) must never overwrite a pending
            // navigation/command frame: the pane drops seq-0 frames until that frame made the
            // surface live, so a static page would stay blank until its next repaint.
            Ok(frame) => {
                if seq != 0 || self.frame.as_ref().is_none_or(|(pending, _)| *pending == 0) {
                    self.nav_meta = None;
                    self.frame = Some((seq, frame));
                } else {
                    self.nav_meta = Some((
                        frame.title,
                        frame.url,
                        frame.can_go_back,
                        frame.can_go_forward,
                        frame.is_error_page,
                    ));
                }
            }
            Err(msg) => self.error = Some((seq, msg, false, is_navigation)),
        }
    }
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
        let mut g = super::cdp_wire::lock(&self.0);
        f(&mut g);
        g.dirty = true;
        drop(g);
        self.1.notify_one();
    }

    pub(super) fn mark_closed(&self) {
        super::cdp_wire::lock(&self.0).closed = true;
        self.1.notify_one();
    }

    pub(super) async fn recv(&self) -> Option<WorkerBatch> {
        loop {
            let b = {
                let mut g = super::cdp_wire::lock(&self.0);
                let closed = g.closed;
                let taken = std::mem::take(&mut *g);
                g.closed = closed;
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
