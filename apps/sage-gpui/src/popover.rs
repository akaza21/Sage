//! Shared dismissible popover/menu host (`deferred` + anchored + `on_mouse_down_out` + Escape)
//! and global `PopoverDismissRegistry` enforcing Sage's app-wide dismissal invariant:
//! every dropdown, popover, picker, and context menu closes on outside click (any mouse button),
//! Escape (independent of focus), item selection, window focus loss, or mode/chat/tab switch,
//! and toggles cleanly when clicking the button that opened it.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, AnyTooltip, App, AppContext as _, Bounds, Div, ElementId, EmptyView,
    Entity, Global, InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, SharedString, Stateful, Styled as _, Window,
    anchored, deferred, div, point, px,
};
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;

pub use crate::chips::filter_chip;

use crate::state::{ActiveOverlay, EditorRailTab, RightPaneLens, SurfacePage, WorkbenchState};
use crate::theme::SagePalette;

const TRIGGER_TOGGLE_GUARD: Duration = Duration::from_millis(2_000);
const TRIGGER_TOGGLE_SLOP_PX: f32 = 24.0;
const EDGE_MARGIN_PX: f32 = 8.0;

/// Window-space anchor for floating popovers and context menus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PopoverAnchor {
    /// Trigger element rectangle in window coordinates; popover opens below/above and flips
    /// to fit the viewport without covering its opening button.
    Button {
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    },
    /// Right-click context menu cursor position in window coordinates.
    Cursor(f32, f32),
}

impl From<Point<Pixels>> for PopoverAnchor {
    fn from(cursor: Point<Pixels>) -> Self {
        Self::Cursor(f32::from(cursor.x), f32::from(cursor.y))
    }
}

/// Shared painted-bounds storage for triggers, surfaces, and viewports.
pub type BoundsCell = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Captures a parent container's painted window-space `Bounds<Pixels>` without creating a hitbox.
/// Works for both `Rc<Cell<Bounds<Pixels>>>` and `Rc<Cell<Option<Bounds<Pixels>>>>`.
pub fn bounds_tracker<T: From<Bounds<Pixels>> + 'static>(slot: Rc<Cell<T>>) -> AnyElement {
    gpui::canvas(
        move |bounds, _, _| slot.set(T::from(bounds)),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub fn anchor_from_button_bounds(
    cell: &BoundsCell,
    fallback_click: Point<Pixels>,
) -> PopoverAnchor {
    match cell.get() {
        Some(bounds) => {
            let left = f32::from(bounds.origin.x);
            let top = f32::from(bounds.origin.y);
            PopoverAnchor::Button {
                left,
                top,
                right: left + f32::from(bounds.size.width),
                bottom: top + f32::from(bounds.size.height),
            }
        }
        None => {
            let (x, y) = (f32::from(fallback_click.x), f32::from(fallback_click.y));
            PopoverAnchor::Button {
                left: x - 11.0,
                top: y - 11.0,
                right: x + 11.0,
                bottom: y + 11.0,
            }
        }
    }
}

/// Viewport-clamped floating popover coordinates relative to its host container.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClampedPopoverPos {
    pub left: f32,
    pub top: f32,
    pub placed_below: bool,
}

/// Placement parameters for `clamp_popover_rect`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopoverPlacement {
    pub anchor: PopoverAnchor,
    pub width: f32,
    pub height: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub container_origin: (f32, f32),
    pub min_left: f32,
    pub prefer_below: bool,
    pub center_horizontally: bool,
    pub gap_above: f32,
    pub gap_below: f32,
}

/// Clamps and flips a floating popover rectangle inside its host container and viewport bounds.
pub fn clamp_popover_rect(spec: PopoverPlacement) -> ClampedPopoverPos {
    let (origin_x, origin_y) = spec.container_origin;
    let container_h = (spec.viewport_h - origin_y).max(spec.height + EDGE_MARGIN_PX * 2.0);
    let max_top = (container_h - spec.height - EDGE_MARGIN_PX).max(EDGE_MARGIN_PX);
    let max_left = (spec.viewport_w - origin_x - spec.width - EDGE_MARGIN_PX).max(spec.min_left);

    match spec.anchor {
        PopoverAnchor::Button {
            left,
            top,
            right,
            bottom,
        } => {
            let local_left = left - origin_x;
            let local_right = right - origin_x;
            let preferred_left = if spec.center_horizontally {
                (local_left + local_right) * 0.5 - spec.width * 0.5
            } else if local_left + spec.width + EDGE_MARGIN_PX <= spec.viewport_w - origin_x {
                local_left
            } else {
                local_right - spec.width
            };
            let clamped_left = preferred_left.clamp(spec.min_left, max_left);
            let above_top = top - spec.height - spec.gap_above - origin_y;
            let below_top = bottom + spec.gap_below - origin_y;

            if spec.prefer_below {
                if below_top + spec.height + EDGE_MARGIN_PX <= container_h {
                    ClampedPopoverPos {
                        left: clamped_left,
                        top: below_top.max(EDGE_MARGIN_PX),
                        placed_below: true,
                    }
                } else if above_top >= EDGE_MARGIN_PX {
                    ClampedPopoverPos {
                        left: clamped_left,
                        top: above_top.min(max_top),
                        placed_below: false,
                    }
                } else {
                    ClampedPopoverPos {
                        left: clamped_left,
                        top: below_top.clamp(EDGE_MARGIN_PX, max_top),
                        placed_below: true,
                    }
                }
            } else if above_top >= EDGE_MARGIN_PX {
                ClampedPopoverPos {
                    left: clamped_left,
                    top: above_top.min(max_top),
                    placed_below: false,
                }
            } else {
                ClampedPopoverPos {
                    left: clamped_left,
                    top: below_top.clamp(EDGE_MARGIN_PX, max_top),
                    placed_below: true,
                }
            }
        }
        PopoverAnchor::Cursor(ax, ay) => ClampedPopoverPos {
            left: (ax + spec.gap_below - origin_x).clamp(spec.min_left, max_left),
            top: (ay + spec.gap_below - origin_y).clamp(EDGE_MARGIN_PX, max_top),
            placed_below: true,
        },
    }
}

type DismissCallback = Rc<dyn Fn(&mut App) -> bool>;

/// Lightweight fingerprint of navigation/mode state; any change closes open popovers app-wide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopoverContextSig {
    window_mode: WorkbenchWindowMode,
    active_chat_id: Option<String>,
    surface_page: SurfacePage,
    right_pane_open: bool,
    right_pane_lens: RightPaneLens,
    active_editor_tab_id: Option<String>,
    editor_rail_tab: EditorRailTab,
    overlay: Option<ActiveOverlay>,
    terminal_open: bool,
}

impl PopoverContextSig {
    pub fn capture(s: &WorkbenchState) -> Self {
        Self {
            window_mode: s.window_mode,
            active_chat_id: s.active_chat_id.clone(),
            surface_page: s.surface_page,
            right_pane_open: s.right_pane_open,
            right_pane_lens: s.right_pane_lens,
            active_editor_tab_id: s.active_editor_tab_id.clone(),
            editor_rail_tab: s.editor_rail_tab,
            overlay: s.overlay,
            terminal_open: s.terminal_open,
        }
    }
}

/// Global coordinator tracking mounted popovers so Escape (`DismissOverlay`), window deactivation,
/// and mode/chat/tab switches close every open popover without requiring focus inside its pane.
#[derive(Default)]
pub struct PopoverDismissRegistry {
    active: HashMap<String, DismissCallback>,
    last_outside_dismiss: Option<(String, Point<Pixels>, Instant)>,
    last_context: Option<PopoverContextSig>,
}

impl Global for PopoverDismissRegistry {}

impl PopoverDismissRegistry {
    fn ensure(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    /// Registers a mounted popover's dismiss callback. The callback must return `true` if the
    /// popover was open and closed, or `false` if it was already closed.
    pub fn register(id: &str, on_dismiss: DismissCallback, cx: &mut App) {
        Self::ensure(cx).active.insert(id.to_owned(), on_dismiss);
    }

    /// Removes a popover from the active registry when closed directly by an item or trigger.
    pub fn unregister(id: &str, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().active.remove(id);
        }
    }

    /// Dismisses `id` in response to an outside mouse-down event at `pos` and records its
    /// coordinates so clicking the opening button collapses instead of closing and reopening,
    /// while clicking elsewhere and then clicking the button opens immediately.
    pub fn dismiss_outside(id: &str, pos: Point<Pixels>, cx: &mut App) -> bool {
        let cb = {
            let reg = Self::ensure(cx);
            reg.last_outside_dismiss = Some((id.to_owned(), pos, Instant::now()));
            reg.active.remove(id)
        };
        cb.is_some_and(|f| f(cx))
    }

    /// Clears the pending outside-dismiss marker after a completed mouse-up cycle.
    pub fn clear_outside_dismiss(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().last_outside_dismiss = None;
        }
    }

    /// Dismisses all currently open popovers (Escape, window blur, mode/chat/tab switch).
    /// Returns `true` if at least one popover was open and dismissed.
    pub fn dismiss_all(cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let callbacks: Vec<DismissCallback> = cx
            .global_mut::<Self>()
            .active
            .drain()
            .map(|(_, cb)| cb)
            .collect();
        let mut any_closed = false;
        for cb in callbacks {
            any_closed |= cb(cx);
        }
        any_closed
    }

    /// Returns whether clicking the trigger button for `id` should open the popover.
    /// Returns `false` if it is already open OR was just dismissed by the mouse-down of this click.
    pub fn should_open_on_toggle(
        id: &str,
        currently_open: bool,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        if currently_open {
            Self::unregister(id, cx);
            return false;
        }
        if cx.has_global::<Self>() {
            let reg = cx.global_mut::<Self>();
            if let Some((prev_id, prev_pos, at)) = reg.last_outside_dismiss.take() {
                if prev_id == id && at.elapsed() <= TRIGGER_TOGGLE_GUARD {
                    let cur = window.mouse_position();
                    let dx = (f32::from(cur.x) - f32::from(prev_pos.x)).abs();
                    let dy = (f32::from(cur.y) - f32::from(prev_pos.y)).abs();
                    if dx <= TRIGGER_TOGGLE_SLOP_PX && dy <= TRIGGER_TOGGLE_SLOP_PX {
                        return false;
                    }
                } else if at.elapsed() <= TRIGGER_TOGGLE_GUARD {
                    reg.last_outside_dismiss = Some((prev_id, prev_pos, at));
                }
            }
        }
        true
    }

    /// Dismisses all open popovers whenever mode, active chat, right-pane tab/file, editor tab,
    /// rail tab, overlay, or terminal dock visibility changes.
    pub fn sync_context(sig: PopoverContextSig, cx: &mut App) {
        let changed = {
            let reg = Self::ensure(cx);
            let prev = reg.last_context.replace(sig.clone());
            prev.is_some_and(|p| p != sig)
        };
        if changed {
            Self::defer_dismiss_all(cx);
        }
    }

    /// Schedules `dismiss_all` on the next foreground turn so callers holding a mutable entity
    /// borrow (such as `WorkbenchState::set_window_mode`) never hit re-entrancy conflicts.
    pub fn defer_dismiss_all(cx: &mut App) {
        cx.defer(|cx| {
            Self::dismiss_all(cx);
        });
    }
}

/// Unified floating popover/menu card surface replacing per-area hand-rolled card helpers.
pub fn popover_surface(palette: &SagePalette) -> Div {
    v_flex()
        .p(px(5.0))
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
}

/// Shared hoverable row container for popover menus (`h=30px`, `px=8px`, `gap=8px`, `rounded=6px`).
pub fn popover_menu_row_shell(id: impl Into<ElementId>, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.row_hover;
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |h| h.bg(hover))
}

fn no_tooltips_from_below() -> AnyElement {
    gpui::canvas(
        |_, window, cx| {
            window.set_tooltip(AnyTooltip {
                view: cx.new(|_| EmptyView).into(),
                mouse_position: window.mouse_position(),
                check_visible_and_update: Rc::new(|_, _, _| true),
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Renders a deferred floating popover inside `anchor`, with unified outside-click (any mouse
/// button), Escape, window-blur, and context-switch dismissal via `PopoverDismissRegistry`.
pub fn render_anchored_popover(
    id: impl Into<SharedString>,
    anchor: Div,
    content: AnyElement,
    on_dismiss: impl Fn(&mut App) -> bool + 'static,
    cx: &mut App,
) -> AnyElement {
    deferred(dismissible(id.into(), anchor, content, on_dismiss, cx))
        .with_priority(3)
        .into_any_element()
}

/// Like `render_anchored_popover`, placed by GPUI beside a button or at the cursor. It moves to
/// the button's other side when that fits better and never leaves the window.
pub fn render_popover_at(
    id: impl Into<SharedString>,
    at: PopoverAnchor,
    (width, gap): (f32, f32),
    content: AnyElement,
    on_dismiss: impl Fn(&mut App) -> bool + 'static,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let placed = match at {
        PopoverAnchor::Button {
            left,
            top,
            right,
            bottom,
        } => {
            let button =
                Bounds::from_corners(point(px(left), px(top)), point(px(right), px(bottom)));
            let room = window.viewport_size().width - button.left();
            let (corner, side) = if px(width + EDGE_MARGIN_PX) <= room {
                (Anchor::BottomLeft, Anchor::TopLeft)
            } else {
                (Anchor::BottomRight, Anchor::TopRight)
            };
            anchored()
                .attach(button, corner)
                .anchor(side)
                .offset(point(px(0.0), px(gap)))
        }
        PopoverAnchor::Cursor(x, y) => anchored().position(point(px(x + gap), px(y + gap))),
    };
    deferred(
        placed
            .snap_to_window_with_margin(px(EDGE_MARGIN_PX))
            .child(dismissible(id.into(), div(), content, on_dismiss, cx)),
    )
    .with_priority(3)
    .into_any_element()
}

pub fn closing<V: 'static>(
    view: &Entity<V>,
    close: fn(&mut V) -> bool,
) -> impl Fn(&mut App) -> bool + Clone + 'static {
    let view = view.downgrade();
    move |cx| {
        let closed = view.update(cx, |view, cx| {
            let was_open = close(view);
            if was_open {
                cx.notify();
            }
            was_open
        });
        closed.unwrap_or(false)
    }
}

fn dismissible(
    id: SharedString,
    host: Div,
    content: AnyElement,
    on_dismiss: impl Fn(&mut App) -> bool + 'static,
    cx: &mut App,
) -> Stateful<Div> {
    let dismiss_rc: DismissCallback = Rc::new(on_dismiss);
    PopoverDismissRegistry::register(id.as_str(), dismiss_rc.clone(), cx);

    let out_id = id.clone();
    let out_cb = dismiss_rc.clone();
    let esc_id = id.clone();
    let esc_cb = dismiss_rc;

    let dbg_id = id.clone();
    host.id(id)
        .debug_selector(move || dbg_id.to_string())
        .occlude()
        .on_mouse_down_out(move |ev: &MouseDownEvent, _, cx| {
            if !PopoverDismissRegistry::dismiss_outside(out_id.as_str(), ev.position, cx) {
                let _ = out_cb(cx);
            }
        })
        .on_key_down(move |ev: &KeyDownEvent, _, cx| {
            if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                PopoverDismissRegistry::unregister(esc_id.as_str(), cx);
                if esc_cb(cx) {
                    cx.stop_propagation();
                }
            }
        })
        .child(no_tooltips_from_below())
        .child(content)
}
