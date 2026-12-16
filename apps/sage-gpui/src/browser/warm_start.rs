//! Worker command/batch types and device viewport presets for `BrowserPane` (`P3-8`).
//! All tab lifecycle transitions (freeze, unload, wake, crash recovery) are owned solely by
//! `BrowserTabLifecycle`.

use std::path::PathBuf;

use gpui::SvgRenderer;

use super::LiveFrame;
use super::cdp_input::KeyInputSpec;
use super::dom_scripts::AutofillOutcome;
use super::preview_fallback::BrowserNavError;
use super::target_handle::AdoptedPopupHandle;
use super::viewport_hygiene::ArtifactSandboxConfig;

#[derive(Default)]
pub(super) enum EngineSurface {
    #[default]
    Idle,
    /// Brand-new tab waiting for its first painted frame (`EE1`): plain page background only.
    BlankPage,
    Live(LiveFrame),
    Error(BrowserNavError),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ViewportSpec {
    pub css_width: u32,
    pub css_height: u32,
    pub device_scale: f64,
    pub physical_width: u32,
    pub physical_height: u32,
    pub display_scale: f64,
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
}

pub(super) type CssRect = (f64, f64, f64, f64);
pub(super) type AnnotationRectQuery = (u8, Option<i64>, CssRect);
pub(super) type AnnotationRectResult = (u8, Option<CssRect>);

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
    Click(f64, f64),
    OpenLinkAt(f64, f64),
    Key(KeyInputSpec),
    InsertText(String),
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
    RefreshAnnotationRects(Vec<AnnotationRectQuery>),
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
    pub annotation_rects: Option<(u64, Vec<AnnotationRectResult>)>,
    pub nav_history: Option<super::context_menu::NavHistoryMenu>,
    pub page_context_hit: Option<((f32, f32), super::context_menu::PageContextHit)>,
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
