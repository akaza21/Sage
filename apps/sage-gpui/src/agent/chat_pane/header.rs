//! Chat pane header (New chat, split controls, chat-scoped Overview badge) and Find bar (`C12`).

use gpui::{
    App, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::super::ChatSlot;
use super::ChatPane;
use super::find_registry::{RenderedFindRegistry, count_text_view_find_matches};
use super::selectable_md::SelectionScope;
use super::user_bubble_body::count_user_bubble_find_matches;
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn render_header(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    s: &WorkbenchState,
    chat_id: Option<&str>,
    loaded: Option<&LoadedChat>,
    is_split: bool,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = slot.tag();
    let is_focused = is_split && chat_id.is_some() && s.active_chat_id.as_deref() == chat_id;
    let show_new = s.sidebar_collapsed && slot == ChatSlot::Primary;
    let title = resolve_chat_title(s, chat_id, loaded);
    let project_name = (!s.is_active_project_private())
        .then(|| s.active_project.as_ref().map(|p| p.name.clone()))
        .flatten();
    let (new_st, swap_st, close_st, find_st) =
        (state.clone(), state.clone(), state.clone(), state.clone());
    let close_cid = chat_id.map(str::to_owned);

    h_flex()
        .h(px(44.0))
        .flex_shrink_0()
        .pl(px(16.0))
        .pr(px(12.0))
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
                        cx.stop_propagation();
                        new_st.update(cx, |st, cx| {
                            st.create_projectless_new_chat(cx);
                        });
                    }),
            )
        })
        .when_some(project_name, |d, pname| {
            d.child(
                Icon::new(IconName::Folder)
                    .size(px(14.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(140.0))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(palette.text_muted)
                    .child(pname),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(palette.text_dim)
                    .child("/"),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .child(title),
        )
        .when(!is_split || is_focused, |d| {
            d.child(
                Button::new(SharedString::from(format!("hdr-chat-find-{slot_tag}")))
                    .icon(IconName::Search)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Find in chat (Ctrl+F)")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        find_st.update(cx, |st, cx| {
                            st.chat_find_open = !st.chat_find_open;
                            cx.notify();
                        });
                    }),
            )
        })
        .when(is_split, |d| {
            d.child(
                Button::new(SharedString::from(format!("swap-split-{slot_tag}")))
                    .icon(IconName::Replace)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Swap split chat panes")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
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
                        cx.stop_propagation();
                        if let Some(cid) = close_cid.as_deref() {
                            close_st.update(cx, |st, cx| st.close_split_slot(cid, cx));
                        }
                    }),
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
        .w_full()
        .flex_shrink_0()
        .h(px(38.0))
        .px(px(14.0))
        .gap(px(8.0))
        .items_center()
        .justify_end()
        .bg(palette.surface_elevated)
        .border_b_1()
        .border_color(palette.hairline)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Icon::new(IconName::Search)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(palette.text_muted),
        )
        .child(
            div().flex_1().max_w(px(280.0)).min_w(px(120.0)).child(
                Input::new(find_input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(true)
                    .text_size(px(13.0))
                    .p_0(),
            ),
        )
        .child(
            div()
                .px(px(4.0))
                .flex_shrink_0()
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FindMatch {
    pub turn_idx: usize,
    pub item_idx: usize,
    pub seg_idx: usize,
    pub occurrence_in_item: usize,
}

pub(super) fn collect_find_matches_across_turns<'a>(
    turns: impl Iterator<Item = &'a sage_acp_store::TurnProjection>,
    needle: &str,
    scope: SelectionScope,
    cx: &App,
) -> Vec<FindMatch> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    let mut item_idx = 0usize;
    for (turn_idx, turn) in turns.enumerate() {
        for item in turn.items.as_slice() {
            match &item.content {
                sage_acp_store::ItemContent::UserPrompt { text } if !text.as_str().is_empty() => {
                    let count = count_user_bubble_find_matches(text.as_str(), needle);
                    for occurrence_in_item in 0..count {
                        matches.push(FindMatch {
                            turn_idx,
                            item_idx,
                            seg_idx: 0,
                            occurrence_in_item,
                        });
                    }
                }
                sage_acp_store::ItemContent::Text { text, .. } if !text.as_str().is_empty() => {
                    for (seg_idx, tv_state) in
                        RenderedFindRegistry::views_for_item(scope, item.id.as_str(), cx)
                    {
                        let count = count_text_view_find_matches(&tv_state, needle, cx);
                        for occurrence_in_item in 0..count {
                            matches.push(FindMatch {
                                turn_idx,
                                item_idx,
                                seg_idx,
                                occurrence_in_item,
                            });
                        }
                    }
                }
                _ => {}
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
    let raw = loaded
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
        .unwrap_or_default();
    crate::shell::display_chat_title(&raw)
}

/// Sticky follow-bottom state machine for `ChatPane`.
///
/// Keeps the transcript pinned to the bottom across async >4 KiB markdown parses
/// and streaming flushes, immediately disengages on any upward user scroll (even a
/// single wheel notch) or Find jump, and re-engages when returning to the bottom
/// or when a new turn begins.
#[derive(Debug, Clone)]
pub struct FollowBottomState {
    following: bool,
    jump_pending: bool,
    last_newest_turn_id: Option<String>,
    last_scroll_y: f32,
}

impl Default for FollowBottomState {
    fn default() -> Self {
        Self::new()
    }
}

impl FollowBottomState {
    pub fn new() -> Self {
        Self {
            following: true,
            jump_pending: false,
            last_newest_turn_id: None,
            last_scroll_y: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.following = true;
        self.jump_pending = false;
        self.last_newest_turn_id = None;
        self.last_scroll_y = 0.0;
    }

    pub fn pause(&mut self) {
        self.following = false;
        self.jump_pending = true;
    }

    pub fn is_following(&self) -> bool {
        self.following
    }

    /// Evaluates one frame given the current scroll position (`cur_y >= 0`, `max_y >= 0`)
    /// and newest turn id; returns `true` when the caller should invoke `scroll_to_bottom()`.
    pub fn step(&mut self, cur_y: f32, max_y: f32, newest_turn_id: Option<&str>) -> bool {
        let cur_y = cur_y.max(0.0);
        let max_y = max_y.max(0.0);
        let new_turn =
            newest_turn_id.is_some() && newest_turn_id != self.last_newest_turn_id.as_deref();
        if new_turn {
            self.last_newest_turn_id = newest_turn_id.map(str::to_owned);
        }
        if self.jump_pending {
            self.jump_pending = false;
            self.following = false;
        } else if new_turn {
            self.following = true;
        } else if self.following {
            if max_y > 1.0 && cur_y + 0.5 < self.last_scroll_y && (max_y - cur_y) > 0.5 {
                self.following = false;
            }
        } else if max_y > 1.0 && cur_y > self.last_scroll_y + 0.5 && (max_y - cur_y) <= 8.0 {
            self.following = true;
        }
        self.last_scroll_y = cur_y;
        self.following
    }

    pub(super) fn sync(
        &mut self,
        scroll_handle: &gpui::ScrollHandle,
        newest_turn_id: Option<&str>,
    ) {
        let max_y = f32::from(scroll_handle.max_offset().y).abs();
        let cur_y = (-f32::from(scroll_handle.offset().y)).max(0.0);
        if self.step(cur_y, max_y, newest_turn_id) {
            scroll_handle.scroll_to_bottom();
        }
    }
}
