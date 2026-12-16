//! Inline hover quick-action buttons (`⋯` More menu and one-click Done/Reopen tick) for sidebar
//! chat rows (`HH1`). Placed inside the row's own line 1 / meta-line slots so hovering never
//! shrinks the row or shifts the right-aligned harness icon.

use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::ChatPullRequest;

use crate::popover::PopoverAnchor;
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::hover_popover::pr_state_style;
use super::menus::{ChatActionTarget, ChatOp, run_chat_op};

/// Renders the `⋯` More actions trigger inside line 1's trailing slot (replacing the relative age
/// label on hover so row width and line-2 harness icon position never change — `HH1`).
pub(super) fn render_row_more_button(
    scope: &'static str,
    chat_id: &str,
    menu_target: ChatActionTarget,
    is_active: bool,
    palette: SagePalette,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let bounds_cell = crate::popover::BoundsCell::default();
    let press_cid = chat_id.to_owned();
    let dbg_btn_id = format!("act-{scope}-{chat_id}");
    div()
        .debug_selector(move || dbg_btn_id.clone())
        .relative()
        .flex_shrink_0()
        .rounded(px(5.0))
        .bg(if is_active {
            palette.row_selected
        } else {
            palette.row_hover
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.more_press_chat_id = Some(press_cid.clone());
                this.hovered_chat_id = Some(press_cid.clone());
            }),
        )
        .child(crate::popover::bounds_tracker(bounds_cell.clone()))
        .child(
            Button::new(SharedString::from(format!("act-{scope}-{chat_id}")))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(IconName::Ellipsis).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip("More actions")
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_chat_actions_menu(
                        menu_target.clone(),
                        &bounds_cell,
                        ev.position(),
                        window,
                        cx,
                    );
                })),
        )
}

/// Renders the one-click `"Mark as done"` / `"Reopen"` button on hover (`HH1`).
/// Routes through the exact same `run_chat_op(ChatOp::Done, ...)` path as the context menu,
/// stops propagation so the chat is not opened, and sits to the left of the right-aligned harness
/// icon so the harness icon never moves.
pub(super) fn render_row_done_button(
    scope: &'static str,
    chat_id: &str,
    target: ChatActionTarget,
    state: gpui::Entity<crate::state::WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let is_done = target.done;
    let dbg_id = format!("done-{scope}-{chat_id}");
    let btn_id = SharedString::from(dbg_id.clone());
    let tip = if is_done { "Reopen" } else { "Mark as done" };
    let icon = if is_done {
        Icon::new(AssetIcon::RotateCcw).size(px(11.5))
    } else {
        Icon::new(IconName::CircleCheck).size(px(12.0))
    };
    let hover_cid = chat_id.to_owned();
    let click_sidebar = cx.entity();
    div()
        .debug_selector(move || dbg_id.clone())
        .flex_shrink_0()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.hovered_chat_id = Some(hover_cid.clone());
            }),
        )
        .child(
            Button::new(btn_id)
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(icon)
                .text_color(palette.text_muted)
                .tooltip(tip)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    run_chat_op(
                        ChatOp::Done,
                        &target,
                        PopoverAnchor::Cursor(0.0, 0.0),
                        &state,
                        &click_sidebar,
                        window,
                        cx,
                    );
                }),
        )
}

/// Renders the linked GitHub PR pill on a chat row's meta line.
pub(super) fn render_row_pr_pill(
    scope: &'static str,
    chat_id: &str,
    pr: &ChatPullRequest,
    state: gpui::Entity<crate::state::WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let (_, pr_col) = pr_state_style(pr.state, palette);
    let cid_hover = chat_id.to_owned();
    let open_url = pr.url.clone();
    h_flex()
        .id(SharedString::from(format!("pr-{scope}-{chat_id}")))
        .px(px(4.5))
        .py(px(0.5))
        .gap(px(3.0))
        .rounded(px(4.0))
        .bg(palette.fill_soft)
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .on_hover(cx.listener(move |this, hov: &bool, _, cx| {
            if *hov {
                if this.hovered_pr_chat_id.as_deref() != Some(cid_hover.as_str()) {
                    this.hovered_pr_chat_id = Some(cid_hover.clone());
                    cx.notify();
                }
            } else if this.hovered_pr_chat_id.as_deref() == Some(cid_hover.as_str()) {
                this.hovered_pr_chat_id = None;
                cx.notify();
            }
        }))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let u = open_url.clone();
            state.update(cx, |s, cx| s.open_or_focus_browser_url(u, cx));
        })
        .child(div().size(px(5.0)).rounded_full().bg(pr_col))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(palette.text_secondary)
                .child(format!("#{}", pr.number)),
        )
}
