use gpui::{AnyElement, App, Div, Entity, MouseButton, Stateful, div, prelude::*, px, relative};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::{MessageAction, ToastMessage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

pub(crate) const MESSAGE_LIST_ID: &str = "message-list";

const LISTED: &str = "message";
const EDITOR_WIDTH: f32 = 450.0;
const EDITOR_BOTTOM: f32 = 36.0;
const LIST_MAX_HEIGHT: f32 = 400.0;
const MAX_IN_EDITOR: usize = 3;
const AGENT_WIDTH: f32 = 320.0;
const ABOVE_COMPOSER: f32 = 148.0;

pub(super) fn message_corner(mode: WorkbenchWindowMode) -> Div {
    let (width, bottom) = match mode {
        WorkbenchWindowMode::Editor => (EDITOR_WIDTH, EDITOR_BOTTOM),
        _ => (AGENT_WIDTH, ABOVE_COMPOSER),
    };
    div()
        .absolute()
        .bottom(px(bottom))
        .right(px(12.0))
        .w(px(width))
        .max_w(relative(0.94))
}

pub(super) fn shown_toasts(state: &WorkbenchState) -> Vec<ToastMessage> {
    let hidden = match state.window_mode {
        WorkbenchWindowMode::Editor => state.toasts.len().saturating_sub(MAX_IN_EDITOR),
        _ => 0,
    };
    state.toasts[hidden..].to_vec()
}

pub(super) fn message_card(
    part: &'static str,
    message: ToastMessage,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> Stateful<Div> {
    let id = message.id;
    let (icon, tint) = if message.in_progress {
        (IconName::LoaderCircle, palette.accent)
    } else if message.is_error {
        (IconName::CircleX, palette.danger)
    } else {
        (IconName::Info, palette.accent)
    };
    let buttons = message.action.map(|action| {
        let (run, other) = match &action {
            MessageAction::Cancel(_) => ("Cancel", None),
            MessageAction::OpenFolder(_) => ("Open", Some(("Not Now", None))),
            MessageAction::OpenWorktree(folder) => {
                let start = MessageAction::StartThreadIn(folder.clone());
                ("Open Worktree", Some(("New Thread There", Some(start))))
            }
            MessageAction::StartThreadIn(_) => ("New Thread There", None),
            MessageAction::OpenChat { .. } => ("Open", None),
        };
        let is_main = other.is_some();
        let (running, other_state) = (state.clone(), state.clone());
        h_flex()
            .justify_end()
            .mt(px(6.0))
            .gap(px(6.0))
            .children(other.map(|(label, other)| {
                Button::new((part, id * 2))
                    .debug_selector(move || format!("{part}-other-{id}"))
                    .small()
                    .label(label)
                    .on_click(move |_, _, cx| {
                        other_state.update(cx, |state, cx| match &other {
                            Some(action) => state.run_message_action(id, action, cx),
                            None => state.forget_message(id, cx),
                        });
                    })
            }))
            .child(
                Button::new((part, id * 2 + 1))
                    .debug_selector(move || format!("{part}-action-{id}"))
                    .small()
                    .when(is_main, Button::primary)
                    .label(run)
                    .on_click(move |_, _, cx| {
                        running.update(cx, |state, cx| state.run_message_action(id, &action, cx));
                    }),
            )
    });
    let is_listed_progress = message.in_progress && part == LISTED;
    let state = state.clone();
    h_flex()
        .id((part, id))
        .debug_selector(move || format!("{part}-card-{id}"))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .items_start()
        .gap(px(8.0))
        .p(px(10.0))
        .child(
            Icon::new(icon)
                .size(px(16.0))
                .mt(px(3.0))
                .flex_shrink_0()
                .text_color(tint),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(13.0))
                .line_height(px(22.0))
                .text_color(palette.text_primary)
                .child(message.message)
                .children(buttons),
        )
        .when(!is_listed_progress, |card| {
            card.child(
                div()
                    .flex_shrink_0()
                    .debug_selector(move || format!("{part}-dismiss-{id}"))
                    .child(
                        ghost_icon_button(
                            format!("{part}-dismiss-{id}"),
                            IconName::Close,
                            "Clear message",
                        )
                        .on_click(move |_, _, cx| {
                            state.update(cx, |state, cx| state.forget_message(id, cx));
                        }),
                    ),
            )
        })
}

pub(super) fn render_message_list(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut App,
) -> Option<AnyElement> {
    let snapshot = state.read(cx);
    let list = &snapshot.message_list;
    if !list.is_open {
        return None;
    }
    let is_empty = list.messages.is_empty();
    let cards: Vec<_> = list
        .messages
        .iter()
        .rev()
        .map(|message| {
            message_card(LISTED, message.clone(), state, palette)
                .border_t_1()
                .border_color(palette.hairline)
        })
        .collect();
    let corner = message_corner(snapshot.window_mode);
    let [clearing, hiding, dismissing] = [(); 3].map(|()| state.clone());
    let card = popover_surface(&palette)
        .w_full()
        .rounded(px(8.0))
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(35.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .gap(px(4.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.0))
                        .text_color(palette.text_secondary)
                        .child(if is_empty { "No messages" } else { "Messages" }),
                )
                .when(!is_empty, |header| {
                    header.child(
                        ghost_icon_button(
                            "message-list-clear",
                            AssetIcon::ListX,
                            "Clear all messages",
                        )
                        .on_click(move |_, _, cx| {
                            clearing.update(cx, |state, cx| state.forget_all_messages(cx));
                        }),
                    )
                })
                .child(
                    ghost_icon_button("message-list-hide", IconName::ChevronDown, "Hide messages")
                        .on_click(move |_, _, cx| {
                            hiding.update(cx, |state, cx| state.show_messages(false, cx));
                        }),
                ),
        )
        .child(
            v_flex()
                .max_h(px(LIST_MAX_HEIGHT))
                .children(cards)
                .overflow_y_scrollbar(),
        );
    Some(render_anchored_popover(
        MESSAGE_LIST_ID,
        corner,
        card.into_any_element(),
        move |cx| {
            dismissing.update(cx, |state, cx| {
                let was_open = state.message_list.is_open;
                state.show_messages(false, cx);
                was_open
            })
        },
        cx,
    ))
}
