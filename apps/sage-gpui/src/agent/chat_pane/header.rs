//! Chat pane header (New chat, split controls, chat-scoped Overview badge) and Find bar (`C12`).

use gpui::{
    Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::super::ChatSlot;
use super::ChatPane;
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn render_header(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    s: &WorkbenchState,
    chat_id: Option<&str>,
    loaded: Option<&LoadedChat>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = slot.tag();
    let is_focused = chat_id.is_some() && s.active_chat_id.as_deref() == chat_id;
    let show_new = s.sidebar_collapsed && slot == ChatSlot::Primary;
    let title = resolve_chat_title(s, chat_id, loaded);
    let (new_st, swap_st, close_st) = (state.clone(), state.clone(), state.clone());
    let close_cid = chat_id.map(str::to_owned);

    h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .pl(px(14.0))
        .pr(px(10.0))
        .items_center()
        .gap(px(8.0))
        .bg(palette.card)
        .border_b_1()
        .border_color(if is_focused {
            palette.accent
        } else {
            palette.hairline
        })
        .when(show_new, |d| {
            d.child(
                Button::new("hdr-new-chat")
                    .icon(IconName::Plus)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("New chat")
                    .on_click(move |_, _, cx| {
                        new_st.update(cx, |st, cx| {
                            st.create_chat_in_active_project(cx);
                        });
                    }),
            )
        })
        .child(
            Icon::new(IconName::Folder)
                .size(px(15.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            Button::new(SharedString::from(format!("swap-split-{slot_tag}")))
                .icon(IconName::Replace)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Swap split chat panes")
                .on_click(move |_, _, cx| {
                    swap_st.update(cx, |st, cx| st.swap_split_chats(cx));
                }),
        )
        .child(
            Button::new(SharedString::from(format!("close-split-{slot_tag}")))
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Close from split")
                .on_click(move |_, _, cx| {
                    if let Some(cid) = close_cid.as_deref() {
                        close_st.update(cx, |st, cx| st.close_split_slot(cid, cx));
                    }
                }),
        )
}

pub(super) fn render_find_bar(
    state: &Entity<WorkbenchState>,
    find_input: &Entity<InputState>,
    match_idx: usize,
    total: usize,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let prev_p = pane.clone();
    let next_p = pane.clone();
    let close_st = state.clone();
    let label = if total == 0 {
        "0".to_owned()
    } else {
        format!("{} of {total}", (match_idx % total) + 1)
    };

    h_flex()
        .id("chat-find-bar")
        .absolute()
        .top(px(10.0))
        .right(px(14.0))
        .h(px(36.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .gap(px(4.0))
        .items_center()
        .rounded(px(10.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Icon::new(IconName::Search)
                .size(px(13.0))
                .text_color(palette.text_muted),
        )
        .child(
            div().w(px(146.0)).child(
                Input::new(find_input)
                    .appearance(false)
                    .bordered(false)
                    .xsmall(),
            ),
        )
        .child(
            div()
                .px(px(4.0))
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            Button::new("find-prev")
                .icon(IconName::ChevronUp)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Previous match")
                .on_click(move |_, _, cx| {
                    prev_p.update(cx, |this, cx| this.step_find_match(-1, cx));
                }),
        )
        .child(
            Button::new("find-next")
                .icon(IconName::ChevronDown)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Next match")
                .on_click(move |_, _, cx| {
                    next_p.update(cx, |this, cx| this.step_find_match(1, cx));
                }),
        )
        .child(
            Button::new("find-close")
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Close search")
                .on_click(move |_, _, cx| {
                    close_st.update(cx, |s, cx| {
                        s.chat_find_open = false;
                        cx.notify();
                    });
                }),
        )
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FindMatch {
    pub turn_idx: usize,
    pub item_idx: usize,
}

pub(super) fn collect_find_matches(loaded: Option<&LoadedChat>, needle: &str) -> Vec<FindMatch> {
    let Some(chat) = loaded else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    let mut item_idx = 0usize;
    // `page.turns` is stored newest-first; iterate chronologically (`.rev()`) to match rendered turn indices.
    for (turn_idx, turn) in chat.page.turns.as_slice().iter().rev().enumerate() {
        for item in turn.items.as_slice() {
            if let sage_acp_store::ItemContent::UserPrompt { text }
            | sage_acp_store::ItemContent::Text { text, .. } = &item.content
                && !text.as_str().is_empty()
                && text.as_str().to_lowercase().contains(needle)
            {
                matches.push(FindMatch { turn_idx, item_idx });
            }
            item_idx += 1;
        }
    }
    matches
}

fn resolve_chat_title(
    s: &WorkbenchState,
    chat_id: Option<&str>,
    loaded: Option<&LoadedChat>,
) -> String {
    loaded
        .map(|l| l.page.title.as_str().to_owned())
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            chat_id.and_then(|cid| {
                s.all_chat_containers()
                    .flat_map(|p| p.rail_chats.iter())
                    .find(|c| c.id == cid)
                    .map(|c| c.title.clone())
            })
        })
        .unwrap_or_else(|| "New chat".into())
}
