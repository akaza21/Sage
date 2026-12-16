//! Inline hover & keyboard quick-action buttons (`⋯` More menu and one-click Done/Reopen tick)
//! for sidebar chat rows (`HH1`, `P2-3`, `KK3`, `JJ3`, `JJ4`, `JJ5`). Placed in fixed-width
//! in-flow right slots so hovering or focusing never shifts title width, PR pill, harness icon,
//! or row height and never overlaps interactive controls.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::PopoverAnchor;
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::{ChatActionTarget, ChatOp, run_chat_op};

/// Guard window (`JJ5`) to ignore an accidental second click on a sliding row's tick right after
/// the previous row moved out on Done/Reopen.
const DONE_DOUBLE_CLICK_GUARD: Duration = Duration::from_millis(500);

fn is_activate_key(ev: &KeyDownEvent) -> bool {
    let k = ev.keystroke.key.as_str();
    k.eq_ignore_ascii_case("enter") || k == "space" || k == " "
}

fn activate_row_done(
    sidebar: &Entity<AgentSidebar>,
    target: &ChatActionTarget,
    window: &mut Window,
    cx: &mut App,
) {
    let state = sidebar.update(cx, |this, _| {
        if this
            .last_done_toggle_at
            .is_some_and(|t| t.elapsed() < DONE_DOUBLE_CLICK_GUARD)
        {
            return None;
        }
        this.last_done_toggle_at = Some(Instant::now());
        this.hovered_chat_id = None;
        this.more_press_chat_id = None;
        Some(this.state.clone())
    });
    if let Some(state) = state {
        run_chat_op(
            ChatOp::Done,
            target,
            PopoverAnchor::Cursor(0.0, 0.0),
            &state,
            sidebar,
            window,
            cx,
        );
    }
}

#[derive(Clone, Copy)]
pub(super) struct QuickActionStyle<'a> {
    pub scope: &'static str,
    pub chat_id: &'a str,
    pub is_active: bool,
    pub palette: SagePalette,
}

fn quick_action_shell(
    dbg_id: String,
    size_px: f32,
    tip: &'static str,
    focus: Option<FocusHandle>,
    style: QuickActionStyle<'_>,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> gpui::Stateful<gpui::Div> {
    let focused = focus.as_ref().is_some_and(|f| f.is_focused(window));
    let press_cid = style.chat_id.to_owned();
    let palette = style.palette;
    h_flex()
        .id(SharedString::from(dbg_id.clone()))
        .debug_selector(move || dbg_id.clone())
        .relative()
        .flex_shrink_0()
        .size(px(size_px))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .bg(if style.is_active {
            palette.row_selected
        } else {
            palette.row_hover
        })
        .border_1()
        .border_color(if focused {
            palette.accent
        } else {
            gpui::transparent_black()
        })
        .text_color(palette.text_muted)
        .hover(move |s| s.bg(palette.fill_soft).text_color(palette.text_primary))
        .when_some(focus, |d, fh| d.track_focus(&fh).tab_index(0))
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.more_press_chat_id = Some(press_cid.clone());
                this.hovered_chat_id = Some(press_cid.clone());
            }),
        )
}

/// Renders the `⋯` More actions trigger inside line 1's fixed-width right overlay (`HH1`, `P2-7`).
pub(super) fn render_row_more_button(
    style: QuickActionStyle<'_>,
    menu_target: ChatActionTarget,
    more_focus: Option<FocusHandle>,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let bounds_cell = crate::popover::BoundsCell::default();
    let click_bounds = bounds_cell.clone();
    let key_target = menu_target.clone();
    let key_bounds = bounds_cell.clone();
    quick_action_shell(
        format!("act-{}-{}", style.scope, style.chat_id),
        20.0,
        "More actions",
        more_focus,
        style,
        window,
        cx,
    )
    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
        cx.stop_propagation();
        this.toggle_chat_actions_menu(
            menu_target.clone(),
            &click_bounds,
            ev.position(),
            window,
            cx,
        );
    }))
    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
        if is_activate_key(ev) {
            cx.stop_propagation();
            let pos = key_bounds
                .get()
                .map(|b| b.center())
                .unwrap_or_else(|| gpui::point(px(0.0), px(0.0)));
            this.toggle_chat_actions_menu(key_target.clone(), &key_bounds, pos, window, cx);
        }
    }))
    .child(crate::popover::bounds_tracker(bounds_cell))
    .child(Icon::new(IconName::Ellipsis).size(px(12.5)))
}

/// Renders the one-click `"Mark as done"` / `"Reopen"` button (`HH1`, `P2-7`, `JJ3`, `JJ4`, `JJ5`).
pub(super) fn render_row_done_button(
    style: QuickActionStyle<'_>,
    target: ChatActionTarget,
    done_focus: Option<FocusHandle>,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let is_done = target.done;
    let icon = if is_done {
        Icon::new(AssetIcon::RotateCcw).size(px(11.0))
    } else {
        Icon::new(IconName::CircleCheck).size(px(11.5))
    };
    let click_target = target.clone();
    let sidebar_click = cx.entity();
    let sidebar_key = cx.entity();
    quick_action_shell(
        format!("done-{}-{}", style.scope, style.chat_id),
        16.0,
        if is_done { "Reopen" } else { "Mark as done" },
        done_focus,
        style,
        window,
        cx,
    )
    .on_click(move |_, window, cx| {
        cx.stop_propagation();
        activate_row_done(&sidebar_click, &click_target, window, cx);
    })
    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
        if is_activate_key(ev) {
            cx.stop_propagation();
            activate_row_done(&sidebar_key, &target, window, cx);
        }
    })
    .child(icon)
}

/// Fixed 16×16 in-flow slot for the meta-row Done/Reopen button so neither the PR pill nor the
/// harness icon ever shifts or overlaps on hover (`P2-3`, `HH1`).
pub(super) fn render_row_done_slot(
    show_more: bool,
    style: QuickActionStyle<'_>,
    target: ChatActionTarget,
    done_focus: Option<FocusHandle>,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    h_flex()
        .w(px(16.0))
        .h(px(16.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .when(show_more, |slot| {
            slot.child(render_row_done_button(
                style, target, done_focus, window, cx,
            ))
        })
}

/// Renders the fixed-width in-flow right slot on Line 1 (relative age at idle, or `[done?, ⋯]`
/// on hover/focus) so the title and paired icon keep fixed widths and never overlap (`P2-3`).
#[expect(clippy::too_many_arguments, reason = "line-1 slot chrome inputs")]
pub(super) fn render_row_line1_right_slot(
    scope: &'static str,
    chat_id: &str,
    age: String,
    show_more: bool,
    show_meta: bool,
    is_active: bool,
    paired: bool,
    target: ChatActionTarget,
    done_fh: Option<FocusHandle>,
    more_fh: Option<FocusHandle>,
    palette: SagePalette,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> AnyElement {
    let slot_w = if show_meta { px(28.0) } else { px(40.0) };
    let mut slot = h_flex()
        .w(slot_w)
        .flex_shrink_0()
        .justify_end()
        .items_center()
        .gap(px(2.0));
    if show_more {
        let style = QuickActionStyle {
            scope,
            chat_id,
            is_active,
            palette,
        };
        if !show_meta {
            slot = slot.child(render_row_done_button(
                style,
                target.clone(),
                done_fh,
                window,
                cx,
            ));
        }
        return slot
            .child(render_row_more_button(style, target, more_fh, window, cx))
            .into_any_element();
    }
    if !age.is_empty() {
        slot = slot.child(
            div()
                .text_size(px(10.5))
                .text_color(if is_active || paired {
                    palette.text_muted
                } else {
                    palette.text_dim
                })
                .child(age),
        );
    }
    slot.into_any_element()
}
