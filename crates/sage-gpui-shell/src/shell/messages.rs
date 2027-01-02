use gpui::{
    AnyElement, App, Div, Entity, MouseButton, SharedString, Stateful, div, prelude::*, px,
    relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use sage_gpui_core::loading::{SpinnerSize, render_spinner};
use sage_gpui_core::popover::{popover_surface, render_anchored_popover};
use sage_gpui_core::state::{MessageAction, ToastMessage, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{NoticeTone, ghost_icon_button, picks, words};

pub(crate) use sage_gpui_core::workbench_shared::MESSAGE_LIST_ID;

const LISTED: &str = "message";
const EDITOR_WIDTH: f32 = 450.0;
const EDITOR_BOTTOM: f32 = 36.0;
const SETTINGS_BOTTOM: f32 = 12.0;
const LIST_MAX_HEIGHT: f32 = 400.0;
const MAX_IN_EDITOR: usize = 3;
const AGENT_WIDTH: f32 = 320.0;
const ABOVE_COMPOSER: f32 = 148.0;
const ABOVE_EDITOR_COMPOSER: f32 = 192.0;

pub(super) fn message_corner(state: &WorkbenchState) -> Div {
    let (width, bottom) = match state.window_mode {
        WorkbenchWindowMode::Editor if state.shows_editor_chat() => {
            (EDITOR_WIDTH, ABOVE_EDITOR_COMPOSER)
        }
        WorkbenchWindowMode::Editor => (EDITOR_WIDTH, EDITOR_BOTTOM),
        _ if state.settings_page_open() => (AGENT_WIDTH, SETTINGS_BOTTOM),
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
    let mark = if message.in_progress {
        let spinner = SharedString::from(format!("{part}-spinner-{id}"));
        render_spinner(spinner, SpinnerSize::Md, palette.accent, true)
    } else if message.is_error {
        NoticeTone::Failure.icon(16.0, &palette).into_any_element()
    } else {
        NoticeTone::Info.icon(16.0, &palette).into_any_element()
    };
    let buttons = message.action.map(|action| {
        let (run, other) = match &action {
            MessageAction::Cancel(_) => ("Cancel", None),
            MessageAction::OpenFolder(..) => ("Open", Some(("Not Now", None))),
            MessageAction::OpenWorktree(host_id, folder) => {
                let start = MessageAction::StartThreadIn(*host_id, folder.clone());
                ("Open Worktree", Some(("New Thread There", Some(start))))
            }
            MessageAction::StartThreadIn(..) => ("New Thread There", None),
            MessageAction::OpenChat { .. } => ("Open", None),
        };
        let is_main = other.is_some();
        h_flex()
            .justify_end()
            .mt(px(6.0))
            .gap(px(6.0))
            .children(other.map(|(label, other)| {
                Button::new((part, id * 2))
                    .debug_selector(move || format!("{part}-other-{id}"))
                    .small()
                    .label(label)
                    .on_click(picks(state, move |state, _, cx| match &other {
                        Some(action) => state.run_message_action(id, action, cx),
                        None => state.forget_message(id, cx),
                    }))
            }))
            .child(
                Button::new((part, id * 2 + 1))
                    .debug_selector(move || format!("{part}-action-{id}"))
                    .small()
                    .when(is_main, Button::primary)
                    .label(run)
                    .on_click(picks(state, move |state, _, cx| {
                        state.run_message_action(id, &action, cx);
                    })),
            )
    });
    let is_listed_progress = message.in_progress && part == LISTED;
    h_flex()
        .id((part, id))
        .debug_selector(move || format!("{part}-card-{id}"))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .items_start()
        .gap(px(8.0))
        .p(px(10.0))
        .child(div().mt(px(3.0)).flex_shrink_0().child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(ui_px(13.0))
                .line_height(ui_px(22.0))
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
                        .on_click(picks(state, move |state, _, cx| {
                            state.forget_message(id, cx)
                        })),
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
    let corner = message_corner(snapshot);
    let dismissing = state.clone();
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
                    words(
                        13.0,
                        palette.text_secondary,
                        if is_empty { "No messages" } else { "Messages" },
                    )
                    .flex_1(),
                )
                .when(!is_empty, |header| {
                    header.child(
                        ghost_icon_button(
                            "message-list-clear",
                            AssetIcon::ListX,
                            "Clear all messages",
                        )
                        .on_click(picks(state, |state, _, cx| state.forget_all_messages(cx))),
                    )
                })
                .child(
                    ghost_icon_button("message-list-hide", IconName::ChevronDown, "Hide messages")
                        .on_click(picks(state, |state, _, cx| state.show_messages(false, cx))),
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
