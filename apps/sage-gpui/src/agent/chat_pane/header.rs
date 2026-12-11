//! Chat pane header (New chat, split controls, chat-scoped Overview badge) and Find bar (`C12`).

use gpui::{
    Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::super::ChatSlot;
use super::{ChatPane, latest_pending_permission};
use crate::state::{ActiveOverlay, LoadedChat, WorkbenchState, chat_edited_files};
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
    let is_split = s.split_chats.is_some();
    let is_focused = chat_id.is_some() && s.active_chat_id.as_deref() == chat_id;
    let show_new = s.sidebar_collapsed && slot == ChatSlot::Primary;
    let title = resolve_chat_title(s, chat_id, loaded);
    let ov_count = overview_badge_count(s, loaded);
    let ov_open = s.overlay == Some(ActiveOverlay::Overview);
    let new_st = state.clone();
    let swap_st = state.clone();
    let close_st = state.clone();
    let ov_st = state.clone();
    let close_cid = chat_id.map(str::to_owned);
    let hover_bg = palette.row_hover;
    let sel_bg = palette.row_selected;
    let ov_fg = if ov_open {
        palette.text_primary
    } else {
        palette.text_secondary
    };

    h_flex()
        .h(px(44.0))
        .flex_shrink_0()
        .pl(px(14.0))
        .pr(px(10.0))
        .items_center()
        .gap(px(8.0))
        .bg(palette.card)
        .border_b_1()
        .border_color(if is_split && is_focused {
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
        .when(is_split, |d| {
            d.child(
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
        })
        .when(!is_split, |d| {
            d.child(
                h_flex()
                    .id(SharedString::from(format!("hdr-overview-{slot_tag}")))
                    .h(px(28.0))
                    .pl(px(8.0))
                    .pr(px(6.0))
                    .gap(px(6.0))
                    .items_center()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(ov_open, |b| b.bg(sel_bg))
                    .hover(move |b| b.bg(hover_bg))
                    .on_click(move |_, _, cx| {
                        ov_st.update(cx, |st, cx| {
                            st.overlay = if st.overlay == Some(ActiveOverlay::Overview) {
                                None
                            } else {
                                Some(ActiveOverlay::Overview)
                            };
                            cx.notify();
                        });
                    })
                    .child(
                        Icon::new(IconName::LayoutDashboard)
                            .size(px(14.0))
                            .text_color(ov_fg),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ov_fg)
                            .child("Overview"),
                    )
                    .child(
                        div()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px(px(4.0))
                            .rounded_full()
                            .bg(palette.accent_muted)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.accent_text)
                            .child(ov_count.to_string()),
                    ),
            )
        })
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
                s.projects
                    .iter()
                    .flat_map(|p| p.rail_chats.iter())
                    .find(|c| c.id == cid)
                    .map(|c| c.title.clone())
            })
        })
        .unwrap_or_else(|| "New chat".into())
}

fn overview_badge_count(s: &WorkbenchState, loaded: Option<&LoadedChat>) -> usize {
    let Some(chat) = loaded else {
        return 0;
    };
    let pid = s
        .active_project
        .as_ref()
        .map(|p| p.id.as_str())
        .unwrap_or(chat.view.project_id.as_str());
    let edited = chat_edited_files(pid, chat, false, &s.turn_changes).len();
    let pending = usize::from(latest_pending_permission(chat).is_some());
    let active = usize::from(chat.view.cancellable_turn_id.is_some());
    edited + pending + active
}
