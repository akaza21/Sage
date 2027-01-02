//! Core Quick Tour (3-stop) & one-time Contextual Tip model, anchor registry,
//! viewport-clamped placement, semantic Light/Dark styling, and motion helpers.

mod layout;

pub use layout::{
    ArrowSide, WALKTHROUGH_CARD_WIDTH_PX, WALKTHROUGH_TIP_CARD_HEIGHT_PX,
    WALKTHROUGH_TOUR_CARD_HEIGHT_PX, WalkthroughPlacement, WalkthroughRect,
    compute_walkthrough_placement, resolve_anchor_rect,
};

use gpui::{AnyElement, App, Bounds, Global, Hsla, Pixels, SpringPlayback, Window, actions};

use crate::platform::{TargetPlatform, choose};
use crate::popover::{BoundsCell, bounds_tracker};
use crate::theme::SagePalette;

actions!(sage_workbench, [StartQuickTour]);

/// Dispatches `StartQuickTour` cleanly from any button (e.g. Settings `Replay Quick Tour`).
pub fn dispatch_start_quick_tour(window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(StartQuickTour), cx);
}

/// Named UI anchor points shared across crates for the Quick Tour and contextual tips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WalkthroughAnchor {
    /// TitleBar `[Surface | Agent | Editor]` segmented switch (Tour stop 1).
    LevelSwitch = 0,
    /// Surface `Now` composer / `New thread` input area (Tour stop 2).
    NewThread = 1,
    /// TitleBar top-right Settings gear button (Tour stop 3).
    Settings = 2,
    /// Agent Overview / right-pane area (`ChangesMovedToEditor` migration tip).
    AgentOverviewChanges = 3,
    /// Editor review bar / companion chat area (`FirstDiffReview` tip).
    EditorReviewCompanion = 4,
}

impl WalkthroughAnchor {
    pub const COUNT: usize = 5;
    pub const ALL: [Self; Self::COUNT] = [
        Self::LevelSwitch,
        Self::NewThread,
        Self::Settings,
        Self::AgentOverviewChanges,
        Self::EditorReviewCompanion,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Global registry holding the latest window-space painted bounds for each anchor.
#[derive(Default)]
pub struct WalkthroughAnchors {
    cells: [BoundsCell; WalkthroughAnchor::COUNT],
}

impl Global for WalkthroughAnchors {}

impl WalkthroughAnchors {
    fn ensure(cx: &mut App) -> &Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global::<Self>()
    }

    pub fn cell(anchor: WalkthroughAnchor, cx: &mut App) -> BoundsCell {
        Self::ensure(cx).cells[anchor.index()].clone()
    }

    pub fn bounds(anchor: WalkthroughAnchor, cx: &App) -> Option<Bounds<Pixels>> {
        cx.try_global::<Self>()
            .and_then(|anchors| anchors.cells[anchor.index()].get())
    }

    pub fn set_bounds(anchor: WalkthroughAnchor, bounds: Option<Bounds<Pixels>>, cx: &mut App) {
        Self::ensure(cx).cells[anchor.index()].set(bounds);
    }
}

/// Initializes the global `WalkthroughAnchors` registry so `&App` render hooks can track bounds.
pub fn init_walkthrough_anchors(cx: &mut App) {
    let _ = WalkthroughAnchors::ensure(cx);
}

/// Returns a non-interactive bounds tracker child that reports its parent's painted bounds
/// for `anchor`. Attach with `.child(register_walkthrough_anchor(anchor, cx))` inside any
/// `relative()` anchor container.
pub fn register_walkthrough_anchor(anchor: WalkthroughAnchor, cx: &mut App) -> AnyElement {
    bounds_tracker(WalkthroughAnchors::cell(anchor, cx))
}

/// Read-only `&App` variant of [`register_walkthrough_anchor`] for stateless render functions
/// (such as the TitleBar, Surface Now composer, Overview, and Editor review bars). Requires
/// [`init_walkthrough_anchors`] to have been called during shell initialization.
pub fn track_walkthrough_anchor(anchor: WalkthroughAnchor, cx: &App) -> Option<AnyElement> {
    let cell = cx.try_global::<WalkthroughAnchors>()?.cells[anchor.index()].clone();
    Some(bounds_tracker(cell))
}

/// Returns the shared `BoundsCell` for `anchor`.
pub fn walkthrough_anchor_cell(anchor: WalkthroughAnchor, cx: &mut App) -> BoundsCell {
    WalkthroughAnchors::cell(anchor, cx)
}

/// Reads the last reported painted bounds for `anchor`, if any.
pub fn walkthrough_anchor_bounds(anchor: WalkthroughAnchor, cx: &App) -> Option<Bounds<Pixels>> {
    WalkthroughAnchors::bounds(anchor, cx)
}

/// Explicitly sets or clears `anchor` bounds (useful for tests or layout resets).
pub fn set_walkthrough_anchor_bounds(
    anchor: WalkthroughAnchor,
    bounds: Option<Bounds<Pixels>>,
    cx: &mut App,
) {
    WalkthroughAnchors::set_bounds(anchor, bounds, cx);
}

/// Clears a previously reported anchor rectangle.
pub fn clear_walkthrough_anchor(anchor: WalkthroughAnchor, cx: &mut App) {
    WalkthroughAnchors::set_bounds(anchor, None, cx);
}

/// Lean 3-stop first-launch Quick Tour (all stops immediately visible on `Surface -> Now`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WalkthroughStop {
    LevelSwitch = 0,
    NewThread = 1,
    Settings = 2,
}

impl WalkthroughStop {
    pub const COUNT: usize = 3;
    pub const ALL: [Self; Self::COUNT] = [Self::LevelSwitch, Self::NewThread, Self::Settings];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn number(self) -> usize {
        self.index() + 1
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::LevelSwitch => Some(Self::NewThread),
            Self::NewThread => Some(Self::Settings),
            Self::Settings => None,
        }
    }

    pub const fn prev(self) -> Option<Self> {
        match self {
            Self::LevelSwitch => None,
            Self::NewThread => Some(Self::LevelSwitch),
            Self::Settings => Some(Self::NewThread),
        }
    }

    pub const fn anchor(self) -> WalkthroughAnchor {
        match self {
            Self::LevelSwitch => WalkthroughAnchor::LevelSwitch,
            Self::NewThread => WalkthroughAnchor::NewThread,
            Self::Settings => WalkthroughAnchor::Settings,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::LevelSwitch => "Level Switch",
            Self::NewThread => "New Thread",
            Self::Settings => "Settings",
        }
    }

    pub const fn shortcut_hint(self, platform: TargetPlatform) -> &'static str {
        match self {
            Self::LevelSwitch => choose(platform, "⌘1 / 2 / 3", "Ctrl+1 / 2 / 3"),
            Self::NewThread => choose(platform, "⌘N", "Ctrl+N"),
            Self::Settings => choose(platform, "⌘,", "Ctrl+,"),
        }
    }

    pub const fn body(self) -> &'static str {
        match self {
            Self::LevelSwitch => {
                "Zoom between Surface for macro triage, Agent for active threads, and Editor for code and diffs."
            }
            Self::NewThread => {
                "Start any new top-level thread here in Now. Side threads live inside Agent's thread sidebar."
            }
            Self::Settings => {
                "One home for harnesses, voice, browser, keyboard shortcuts, and editor options."
            }
        }
    }

    pub fn step_counter(self) -> String {
        format!("{} of {}", self.number(), Self::COUNT)
    }

    pub fn aria_label(self) -> String {
        format!(
            "Quick Tour, step {} of {}: {}",
            self.number(),
            Self::COUNT,
            self.title()
        )
    }
}

/// Moment-of-need contextual tips shown at most once and persisted in `settings.db`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContextualTip {
    /// Existing-user migration tip shown once when visiting Agent after the layout redesign.
    ChangesMovedToEditor,
    /// First-diff tip shown once when opening a diff or entering Editor review from a chat.
    FirstDiffReview,
}

impl ContextualTip {
    pub const ALL: [Self; 2] = [Self::ChangesMovedToEditor, Self::FirstDiffReview];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ChangesMovedToEditor => "changes_moved_to_editor",
            Self::FirstDiffReview => "first_diff_review",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "changes_moved_to_editor" => Some(Self::ChangesMovedToEditor),
            "first_diff_review" => Some(Self::FirstDiffReview),
            _ => None,
        }
    }

    pub const fn anchor(self) -> WalkthroughAnchor {
        match self {
            Self::ChangesMovedToEditor => WalkthroughAnchor::AgentOverviewChanges,
            Self::FirstDiffReview => WalkthroughAnchor::EditorReviewCompanion,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::ChangesMovedToEditor => "Changes & Files moved to Editor",
            Self::FirstDiffReview => "Review beside your chat",
        }
    }

    pub const fn body(self) -> &'static str {
        match self {
            Self::ChangesMovedToEditor => {
                "Agent's right pane now focuses on Artifacts, Preview, Terminal, and Subagents. Use Overview's Changes or Files links to jump straight into Editor."
            }
            Self::FirstDiffReview => {
                "Your thread stays docked beside the code on wide windows (or as a bottom-right pill when narrow). Click \"Back to Agent\" anytime to return."
            }
        }
    }

    pub const fn dismiss_label(self) -> &'static str {
        "Got it"
    }

    pub const fn secondary_action_label(self) -> Option<&'static str> {
        match self {
            Self::ChangesMovedToEditor => Some("Open Editor"),
            Self::FirstDiffReview => None,
        }
    }

    pub fn aria_label(self) -> String {
        format!("Tip: {}", self.title())
    }
}

/// Active walkthrough presentation (either the 3-stop Quick Tour or a contextual one-time tip).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveWalkthrough {
    Tour(WalkthroughStop),
    Tip(ContextualTip),
}

impl ActiveWalkthrough {
    pub const fn anchor(self) -> WalkthroughAnchor {
        match self {
            Self::Tour(stop) => stop.anchor(),
            Self::Tip(tip) => tip.anchor(),
        }
    }

    pub const fn is_tour(self) -> bool {
        matches!(self, Self::Tour(_))
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Tour(stop) => stop.title(),
            Self::Tip(tip) => tip.title(),
        }
    }

    pub const fn body(self) -> &'static str {
        match self {
            Self::Tour(stop) => stop.body(),
            Self::Tip(tip) => tip.body(),
        }
    }

    pub fn aria_label(self) -> String {
        match self {
            Self::Tour(stop) => stop.aria_label(),
            Self::Tip(tip) => tip.aria_label(),
        }
    }
}

/// Semantic Light & Dark palette slice for walkthrough backdrop, spotlight ring, arrow, and card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughPalette {
    pub is_dark: bool,
    pub scrim: Hsla,
    pub ring: Hsla,
    pub ring_glow: Hsla,
    pub card_bg: Hsla,
    pub card_border: Hsla,
    pub badge_bg: Hsla,
    pub badge_fg: Hsla,
    pub shortcut_bg: Hsla,
    pub shortcut_fg: Hsla,
    pub title_fg: Hsla,
    pub body_fg: Hsla,
    pub muted_fg: Hsla,
    pub dot_active: Hsla,
    pub dot_inactive: Hsla,
    pub primary_bg: Hsla,
    pub primary_hover: Hsla,
    pub primary_fg: Hsla,
    pub secondary_bg: Hsla,
    pub secondary_hover: Hsla,
    pub secondary_border: Hsla,
    pub secondary_fg: Hsla,
    pub disabled_fg: Hsla,
}

impl WalkthroughPalette {
    /// Derives every walkthrough surface, text, border, and accent token from `SagePalette`.
    pub fn from_sage(palette: &SagePalette) -> Self {
        Self {
            is_dark: palette.is_dark,
            scrim: gpui::black().opacity(if palette.is_dark { 0.56 } else { 0.34 }),
            ring: palette.accent,
            ring_glow: palette
                .accent
                .opacity(if palette.is_dark { 0.36 } else { 0.24 }),
            card_bg: palette.popover,
            card_border: palette.hairline_strong,
            badge_bg: palette.accent_surface,
            badge_fg: palette.accent_text,
            shortcut_bg: palette.row_selected,
            shortcut_fg: palette.text_secondary,
            title_fg: palette.text_primary,
            body_fg: palette.text_secondary,
            muted_fg: palette.text_muted,
            dot_active: palette.accent,
            dot_inactive: palette.hairline_strong,
            primary_bg: palette.accent,
            primary_hover: palette.accent_hover,
            primary_fg: palette.on_accent(),
            secondary_bg: palette.row_selected,
            secondary_hover: palette.row_hover,
            secondary_border: palette.hairline_strong,
            secondary_fg: palette.text_primary,
            disabled_fg: palette.text_disabled,
        }
    }
}

/// Returns `SpringPlayback::Completed` (instant snap) when Reduce Motion is enabled,
/// and `SpringPlayback::Running` (animated with `SETTLE`) otherwise.
pub const fn walkthrough_spring_playback(reduce_motion: bool) -> SpringPlayback {
    if reduce_motion {
        SpringPlayback::Completed
    } else {
        SpringPlayback::Running
    }
}
