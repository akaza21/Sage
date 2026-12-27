//! The headers that open and close a part of an answer, and the body below them.

use std::collections::{HashMap, HashSet};

use gpui::{
    App, Div, Entity, Hsla, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::h_flex;

use super::ChatPane;
use crate::theme::SagePalette;

/// Whether a part is open: what the person chose, else what the settings say.
pub(super) fn is_open(chosen: &HashMap<String, bool>, key: &str, by_default: bool) -> bool {
    chosen.get(key).copied().unwrap_or(by_default)
}

/// Opens or closes a part. A choice that matches the default is forgotten, so the part follows
/// later changes in `Settings -> Chats`.
pub(super) fn flip_from_default(chosen: &mut HashMap<String, bool>, key: &str, by_default: bool) {
    if is_open(chosen, key, by_default) == by_default {
        chosen.insert(key.to_owned(), !by_default);
    } else {
        chosen.remove(key);
    }
}

pub(super) fn flip(keys: &mut HashSet<String>, key: &str) {
    if !keys.remove(key) {
        keys.insert(key.to_owned());
    }
}

pub(super) fn fold_header(key: &str) -> Stateful<Div> {
    h_flex()
        .id(SharedString::from(key.to_owned()))
        .h(px(26.0))
        .px(px(4.0))
        .gap(px(7.0))
        .rounded(px(6.0))
}

/// Runs `fold` with `key` when `header` is clicked.
pub(super) fn folds(
    header: Stateful<Div>,
    key: String,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    fold: impl Fn(&mut ChatPane, &str) + 'static,
) -> Stateful<Div> {
    let (pane, hover) = (pane.clone(), palette.row_hover);
    header
        .cursor_pointer()
        .hover(move |header| header.bg(hover))
        .on_click(move |_, _, cx| {
            pane.update(cx, |pane, cx| {
                fold(pane, &key);
                pane.keep_header_in_place(cx);
                cx.notify();
            });
        })
}

impl ChatPane {
    fn keep_header_in_place(&mut self, cx: &App) {
        let chat = self.last_chat_id.as_deref();
        if chat.is_none_or(|chat| !self.state.read(cx).has_live_turn(chat)) {
            self.stop_following();
        }
    }
}

/// `content` below its header, with a line at its side.
pub(super) fn fold_body(content: Div, line: Hsla) -> Div {
    let content = content.flex_1().min_w_0().pl(px(13.5));
    h_flex()
        .w_full()
        .min_w_0()
        .pl(px(10.5))
        .child(content.border_l_1().border_color(line))
}
