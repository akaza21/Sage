//! Viewport-clamped spotlight, popover card, and directional arrow geometry for walkthroughs.

use gpui::{Bounds, Pixels};

use super::WalkthroughAnchor;

const EDGE_MARGIN_PX: f32 = 12.0;
const SPOTLIGHT_PAD_PX: f32 = 4.0;
const CARD_GAP_PX: f32 = 12.0;
const ARROW_CORNER_INSET_PX: f32 = 22.0;
const NARROW_EDITOR_THRESHOLD_PX: f32 = 860.0;

pub const WALKTHROUGH_CARD_WIDTH_PX: f32 = 324.0;
pub const WALKTHROUGH_TOUR_CARD_HEIGHT_PX: f32 = 176.0;
pub const WALKTHROUGH_TIP_CARD_HEIGHT_PX: f32 = 164.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl WalkthroughRect {
    pub const fn right(self) -> f32 {
        self.left + self.width
    }

    pub const fn bottom(self) -> f32 {
        self.top + self.height
    }

    pub fn center_x(self) -> f32 {
        self.left + self.width * 0.5
    }

    pub fn center_y(self) -> f32 {
        self.top + self.height * 0.5
    }

    fn clamp_to_viewport(self, vw: f32, vh: f32, margin: f32) -> Self {
        let max_w = (vw - margin * 2.0).max(16.0);
        let max_h = (vh - margin * 2.0).max(16.0);
        let width = self.width.clamp(16.0, max_w);
        let height = self.height.clamp(16.0, max_h);
        let left = self.left.clamp(margin, (vw - margin - width).max(margin));
        let top = self.top.clamp(margin, (vh - margin - height).max(margin));
        Self {
            left,
            top,
            width,
            height,
        }
    }
}

/// Which edge of the popover card displays the directional pointer arrow toward the spotlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowSide {
    Top,
    Bottom,
    Left,
    Right,
}

/// Computed window-space placement for the spotlight ring, popover card, and pointer arrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughPlacement {
    pub spotlight: WalkthroughRect,
    pub card: WalkthroughRect,
    pub arrow_side: ArrowSide,
    pub arrow_offset: f32,
    pub used_fallback: bool,
}

fn fallback_anchor_rect(anchor: WalkthroughAnchor, viewport: (f32, f32)) -> WalkthroughRect {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let raw = match anchor {
        WalkthroughAnchor::LevelSwitch => WalkthroughRect {
            left: 46.0,
            top: 6.0,
            width: 214.0_f32.min(vw * 0.5),
            height: 28.0,
        },
        WalkthroughAnchor::NewThread => {
            let width = (vw - 80.0).clamp(240.0, 680.0);
            WalkthroughRect {
                left: (vw - width) * 0.5,
                top: (vh - 132.0).max(vh * 0.55),
                width,
                height: 88.0,
            }
        }
        WalkthroughAnchor::Settings => WalkthroughRect {
            left: (vw - 178.0).max(16.0),
            top: 6.0,
            width: 30.0,
            height: 28.0,
        },
        WalkthroughAnchor::AgentOverviewChanges => WalkthroughRect {
            left: 14.0,
            top: (vh * 0.58).clamp(80.0, (vh - 120.0).max(80.0)),
            width: 236.0_f32.min(vw * 0.36),
            height: 82.0,
        },
        WalkthroughAnchor::EditorReviewCompanion => {
            if vw >= NARROW_EDITOR_THRESHOLD_PX {
                WalkthroughRect {
                    left: (vw - 348.0).max(16.0),
                    top: (vh - 140.0).max(120.0),
                    width: 332.0_f32.min(vw * 0.4),
                    height: 84.0,
                }
            } else {
                WalkthroughRect {
                    left: (vw - 184.0).max(16.0),
                    top: (vh - 54.0).max(48.0),
                    width: 168.0,
                    height: 36.0,
                }
            }
        }
    };
    raw.clamp_to_viewport(vw, vh, 4.0)
}

/// Resolves an anchor's window-space rectangle, falling back cleanly if bounds are absent,
/// degenerate, or completely outside the viewport.
pub fn resolve_anchor_rect(
    anchor: WalkthroughAnchor,
    reported: Option<Bounds<Pixels>>,
    viewport: (f32, f32),
) -> (WalkthroughRect, bool) {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    if let Some(bounds) = reported {
        let left = f32::from(bounds.origin.x);
        let top = f32::from(bounds.origin.y);
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let finite = left.is_finite() && top.is_finite() && width.is_finite() && height.is_finite();
        let intersects = left + width > 0.0 && left < vw && top + height > 0.0 && top < vh;
        if finite && width >= 4.0 && height >= 4.0 && intersects {
            let x0 = left.clamp(0.0, vw - 4.0);
            let y0 = top.clamp(0.0, vh - 4.0);
            let x1 = (left + width).clamp(x0 + 4.0, vw);
            let y1 = (top + height).clamp(y0 + 4.0, vh);
            return (
                WalkthroughRect {
                    left: x0,
                    top: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                },
                false,
            );
        }
    }
    (fallback_anchor_rect(anchor, (vw, vh)), true)
}

/// Computes viewport-clamped spotlight, popover card, and arrow geometry for `anchor`.
pub fn compute_walkthrough_placement(
    anchor: WalkthroughAnchor,
    reported: Option<Bounds<Pixels>>,
    viewport: (f32, f32),
    card_size: (f32, f32),
) -> WalkthroughPlacement {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let (raw_anchor, used_fallback) = resolve_anchor_rect(anchor, reported, (vw, vh));
    let spotlight = WalkthroughRect {
        left: raw_anchor.left - SPOTLIGHT_PAD_PX,
        top: raw_anchor.top - SPOTLIGHT_PAD_PX,
        width: raw_anchor.width + SPOTLIGHT_PAD_PX * 2.0,
        height: raw_anchor.height + SPOTLIGHT_PAD_PX * 2.0,
    }
    .clamp_to_viewport(vw, vh, 2.0);

    let card_w = card_size.0.min((vw - EDGE_MARGIN_PX * 2.0).max(200.0));
    let card_h = card_size.1.min((vh - EDGE_MARGIN_PX * 2.0).max(120.0));

    let order = match anchor {
        WalkthroughAnchor::LevelSwitch | WalkthroughAnchor::Settings => [
            ArrowSide::Top,
            ArrowSide::Bottom,
            ArrowSide::Right,
            ArrowSide::Left,
        ],
        WalkthroughAnchor::NewThread => [
            ArrowSide::Bottom,
            ArrowSide::Top,
            ArrowSide::Left,
            ArrowSide::Right,
        ],
        WalkthroughAnchor::AgentOverviewChanges => [
            ArrowSide::Left,
            ArrowSide::Bottom,
            ArrowSide::Top,
            ArrowSide::Right,
        ],
        WalkthroughAnchor::EditorReviewCompanion => [
            ArrowSide::Right,
            ArrowSide::Bottom,
            ArrowSide::Top,
            ArrowSide::Left,
        ],
    };

    let fits = |side: ArrowSide| -> bool {
        match side {
            ArrowSide::Top => spotlight.bottom() + CARD_GAP_PX + card_h + EDGE_MARGIN_PX <= vh,
            ArrowSide::Bottom => spotlight.top - CARD_GAP_PX - card_h >= EDGE_MARGIN_PX,
            ArrowSide::Left => spotlight.right() + CARD_GAP_PX + card_w + EDGE_MARGIN_PX <= vw,
            ArrowSide::Right => spotlight.left - CARD_GAP_PX - card_w >= EDGE_MARGIN_PX,
        }
    };
    let clearance = |side: ArrowSide| -> f32 {
        match side {
            ArrowSide::Top => vh - spotlight.bottom(),
            ArrowSide::Bottom => spotlight.top,
            ArrowSide::Left => vw - spotlight.right(),
            ArrowSide::Right => spotlight.left,
        }
    };

    let arrow_side = order
        .into_iter()
        .find(|&side| fits(side))
        .unwrap_or_else(|| {
            order
                .into_iter()
                .max_by(|a, b| clearance(*a).total_cmp(&clearance(*b)))
                .unwrap_or(ArrowSide::Top)
        });

    let ideal = match arrow_side {
        ArrowSide::Top => WalkthroughRect {
            left: spotlight.center_x() - card_w * 0.5,
            top: spotlight.bottom() + CARD_GAP_PX,
            width: card_w,
            height: card_h,
        },
        ArrowSide::Bottom => WalkthroughRect {
            left: spotlight.center_x() - card_w * 0.5,
            top: spotlight.top - CARD_GAP_PX - card_h,
            width: card_w,
            height: card_h,
        },
        ArrowSide::Left => WalkthroughRect {
            left: spotlight.right() + CARD_GAP_PX,
            top: spotlight.center_y() - card_h * 0.5,
            width: card_w,
            height: card_h,
        },
        ArrowSide::Right => WalkthroughRect {
            left: spotlight.left - CARD_GAP_PX - card_w,
            top: spotlight.center_y() - card_h * 0.5,
            width: card_w,
            height: card_h,
        },
    };
    let card = ideal.clamp_to_viewport(vw, vh, EDGE_MARGIN_PX);

    let arrow_offset = match arrow_side {
        ArrowSide::Top | ArrowSide::Bottom => {
            let max_x = (card.width - ARROW_CORNER_INSET_PX).max(ARROW_CORNER_INSET_PX);
            (spotlight.center_x() - card.left).clamp(ARROW_CORNER_INSET_PX, max_x)
        }
        ArrowSide::Left | ArrowSide::Right => {
            let max_y = (card.height - ARROW_CORNER_INSET_PX).max(ARROW_CORNER_INSET_PX);
            (spotlight.center_y() - card.top).clamp(ARROW_CORNER_INSET_PX, max_y)
        }
    };

    WalkthroughPlacement {
        spotlight,
        card,
        arrow_side,
        arrow_offset,
        used_fallback,
    }
}
