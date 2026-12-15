//! Pure warm-start lifecycle policy (with 60 s idle-sleep teardown) and device viewport presets.

use std::path::PathBuf;
use std::time::Duration;

use gpui::SvgRenderer;

use super::cdp_input::KeyInputSpec;
use super::dom_scripts::AutofillOutcome;
use super::viewport_hygiene::ArtifactSandboxConfig;

pub(super) type ViewportSpec = (u32, u32, f64, bool);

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

pub(super) enum WorkerCommand {
    Navigate(String),
    CaptureFrame,
    GoBack,
    GoForward,
    Reload,
    SetViewport(ViewportSpec),
    SetColorScheme(bool),
    Click(f64, f64),
    OpenLinkAt(f64, f64),
    Key(KeyInputSpec),
    Find(String),
    Inspect {
        x: f64,
        y: f64,
        chat_key: String,
    },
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

/// Standby warm-started Chromium processes tear down after 60 s of inactivity so
/// unused Preview holds 0 MB RAM both at startup and while idle.
pub const BROWSER_WARM_IDLE_SLEEP: Duration = Duration::from_secs(60);

/// Short delay before background auto-warm starts after opening an empty Preview
/// pane, avoiding an extra hop when a caller immediately invokes `load_url`.
pub(super) const BROWSER_WARM_START_DELAY: Duration = Duration::from_millis(60);

pub(super) enum StartMode {
    Navigate(String),
    BlankLive,
    WarmStandby,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewWarmState {
    /// No Chromium process is running (0 MB RAM).
    #[default]
    Cold,
    /// Headless Chromium is launching lazily in background standby.
    Warming,
    /// Headless Chromium is connected and idle, ready for instant first navigation.
    WarmReady,
    /// An explicit page or live preview is active.
    Active,
    /// The user explicitly clicked "Stop live engine"; suppress auto-warm until explicit intent.
    UserStopped,
}

/// Deterministic state machine coordinating opt-in warm-start and 60 s idle-sleep teardown.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreviewWarmLifecycle {
    state: PreviewWarmState,
}

impl PreviewWarmLifecycle {
    pub const fn new() -> Self {
        Self {
            state: PreviewWarmState::Cold,
        }
    }

    pub const fn state(&self) -> PreviewWarmState {
        self.state
    }

    pub const fn is_standby(&self) -> bool {
        matches!(
            self.state,
            PreviewWarmState::Warming | PreviewWarmState::WarmReady
        )
    }

    /// Requests a background warm-start. Returns `true` when the caller should spawn
    /// a `WarmStandby` worker.
    ///
    /// - Refuses when the preview is not visible (0 MB RAM when unused/hidden).
    /// - Respects `UserStopped` for passive auto-warm, but admits explicit user intent
    ///   (such as focusing the URL bar or calling `BrowserPane::warm_start`).
    pub fn request_warm_start(&mut self, visible: bool, explicit_user_intent: bool) -> bool {
        if !visible {
            return false;
        }
        let allowed = match self.state {
            PreviewWarmState::Cold => true,
            PreviewWarmState::UserStopped => explicit_user_intent,
            PreviewWarmState::Warming | PreviewWarmState::WarmReady | PreviewWarmState::Active => {
                false
            }
        };
        if allowed {
            self.state = PreviewWarmState::Warming;
        }
        allowed
    }

    pub fn on_warm_ready(&mut self) {
        if self.state == PreviewWarmState::Warming {
            self.state = PreviewWarmState::WarmReady;
        }
    }

    pub fn on_navigate(&mut self) {
        self.state = PreviewWarmState::Active;
    }

    /// Called when the 60 s standby idle timer expires. Returns `true` iff a standby
    /// engine should be torn down to reclaim RAM (never tears down an `Active` page).
    pub fn on_warm_idle_timeout(&mut self) -> bool {
        if self.is_standby() {
            self.state = PreviewWarmState::Cold;
            true
        } else {
            false
        }
    }

    pub fn on_user_stop(&mut self) {
        self.state = PreviewWarmState::UserStopped;
    }

    pub fn on_worker_closed(&mut self) {
        if self.state != PreviewWarmState::UserStopped {
            self.state = PreviewWarmState::Cold;
        }
    }
}

#[derive(Default)]
pub(super) struct WorkerBatch {
    pub frame: Option<(u64, super::LiveFrame)>,
    pub fallback: Option<(u64, super::fetch::PreviewState, Option<String>)>,
    pub find: Option<(u64, usize)>,
    pub inspect: Option<(
        u64,
        String,
        Result<super::chromium::InspectedElement, String>,
    )>,
    pub new_tab_urls: Vec<String>,
    pub audible: Option<bool>,
    pub ephemeral_profile_warning: bool,
    pub error: Option<(u64, String, bool)>,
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
        let mut g = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut g);
        g.dirty = true;
        drop(g);
        self.1.notify_one();
    }

    pub(super) fn mark_closed(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed = true;
        self.1.notify_one();
    }

    pub(super) async fn recv(&self) -> Option<WorkerBatch> {
        loop {
            let b = {
                let mut g = self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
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
