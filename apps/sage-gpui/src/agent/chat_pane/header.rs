//! Chat pane header (breadcrumb, split controls) and Find bar (`C12`).

use gpui::{
    App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Styled,
    div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::ChatSlot;
use super::ChatPane;
use super::header_breadcrumb::{
    HeaderBreadcrumbProps, OverflowToggleHandler, render_header_breadcrumb,
};
use super::pinned_request::render_pin_button;
use crate::agent::widgets::open_chat_in_editor_button;
use crate::shell::{FindInChat, with_keys};
use crate::state::{SubagentTranscriptView, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ghost_icon_button, status_label};

pub(super) struct HeaderRenderProps<'a> {
    pub slot: ChatSlot,
    pub chat_id: Option<&'a str>,
    pub subagent_stack: &'a [SubagentTranscriptView],
    pub overflow_open: bool,
    pub narrow: bool,
    pub on_toggle_overflow: OverflowToggleHandler,
    pub is_split: bool,
}

pub(super) fn render_header(
    state: &Entity<WorkbenchState>,
    props: HeaderRenderProps<'_>,
    palette: &SagePalette,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let slot = props.slot;
    let chat_id = props.chat_id;
    let is_split = props.is_split;
    let slot_tag = slot.tag();
    let s = state.read(cx);
    let is_focused = is_split && chat_id.is_some() && s.active_chat_id.as_deref() == chat_id;
    let row = chat_id.and_then(|chat_id| s.thread_of_chat(chat_id));
    let is_side_chat = row.is_some_and(|row| Some(row.thread.thread_id.as_str()) != chat_id);
    let title = s.shown_chat_title(chat_id.unwrap_or_default());
    let named_in_title_bar =
        s.split_chats.is_none() && !is_side_chat && props.subagent_stack.is_empty();
    let status = chat_id
        .filter(|_| is_split)
        .and_then(|chat_id| s.chat_status(chat_id));
    let computer =
        (is_split && !props.narrow).then(|| SharedString::from(s.local_device_name().to_owned()));
    let pin = render_pin_button(s, state, chat_id, slot_tag, palette)
        .filter(|_| props.subagent_stack.is_empty() && (!is_split || is_focused));
    let editor = open_chat_in_editor_button(s, state, chat_id, slot, palette);
    let (swap_st, close_st) = (state.clone(), state.clone());
    let (find_st, back_st) = (state.clone(), state.clone());
    let close_cid = chat_id.map(str::to_owned);
    let breadcrumb = render_header_breadcrumb(
        HeaderBreadcrumbProps {
            slot_tag,
            chat_title: title,
            subagent_stack: props.subagent_stack,
            overflow_open: props.overflow_open,
            on_toggle_overflow: props.on_toggle_overflow,
        },
        state,
        palette,
        cx,
    );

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
        .child(match status {
            _ if named_in_title_bar => div().into_any_element(),
            _ if !props.subagent_stack.is_empty() => {
                let parents = props.subagent_stack.len() - 1;
                ghost_icon_button(
                    format!("hdr-subagent-back-{slot_tag}"),
                    IconName::ArrowLeft,
                    "Back to the parent chat",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    back_st.update(cx, |st, cx| st.truncate_subagent_stack(parents, cx));
                })
                .into_any_element()
            }
            Some(status) => status_label(format!("hdr-status-{slot_tag}"), status, palette)
                .mr(px(4.0))
                .into_any_element(),
            None => Icon::new(if is_side_chat {
                AssetIcon::CornerDownRight
            } else {
                AssetIcon::MessageSquare
            })
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(palette.text_muted)
            .into_any_element(),
        })
        .child(if named_in_title_bar {
            div().flex_1().into_any_element()
        } else {
            breadcrumb
        })
        .children(computer.map(|computer| {
            div()
                .flex_shrink_0()
                .max_w(px(140.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(computer)
        }))
        .children(pin)
        .when(!is_split || is_focused, |d| {
            let find_id = SharedString::from(format!("hdr-chat-find-{slot_tag}"));
            let find_sel = find_id.clone();
            d.children(editor).child(
                ghost_icon_button(
                    find_id,
                    Icon::new(IconName::Search).text_color(palette.text_secondary),
                    with_keys("Find in chat", &FindInChat, cx),
                )
                .debug_selector(move || find_sel.to_string())
                .small()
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
                ghost_icon_button(
                    format!("swap-split-{slot_tag}"),
                    IconName::Replace,
                    "Swap split chat panes",
                )
                .small()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    swap_st.update(cx, |st, cx| st.swap_split_chats(cx));
                }),
            )
            .child(
                ghost_icon_button(
                    format!("close-split-{slot_tag}"),
                    IconName::Close,
                    "Close from split",
                )
                .small()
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
    has_unloaded_history: bool,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> impl IntoElement {
    let prev_p = pane.clone();
    let next_p = pane.clone();
    let close_st = state.clone();
    let suffix = if has_unloaded_history {
        " (loaded)"
    } else {
        ""
    };
    let label = if total == 0 {
        format!("0{suffix}")
    } else {
        format!("{} of {total}{suffix}", (match_idx % total) + 1)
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
            ghost_icon_button("find-prev", IconName::ChevronUp, "Previous match").on_click(
                move |_, _, cx| {
                    prev_p.update(cx, |this, cx| this.step_find_match(-1, cx));
                },
            ),
        )
        .child(
            ghost_icon_button("find-next", IconName::ChevronDown, "Next match").on_click(
                move |_, _, cx| {
                    next_p.update(cx, |this, cx| this.step_find_match(1, cx));
                },
            ),
        )
        .child(
            ghost_icon_button("find-close", IconName::Close, "Close search").on_click(
                move |_, _, cx| {
                    close_st.update(cx, |s, cx| {
                        s.chat_find_open = false;
                        cx.notify();
                    });
                },
            ),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FindMatch {
    pub turn_idx: usize,
    pub item_idx: usize,
    pub seg_idx: usize,
    pub occurrence_in_item: usize,
    pub is_user_prompt: bool,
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
        *self = Self::new();
    }

    pub fn pause(&mut self) {
        self.following = false;
        self.jump_pending = true;
    }

    pub fn is_following(&self) -> bool {
        self.following
    }

    pub fn sync_offset(&mut self, cur_y: f32) {
        self.last_scroll_y = cur_y.max(0.0);
    }

    /// Evaluates one frame given the current scroll position (`cur_y >= 0`, `max_y >= 0`)
    /// and newest turn id; returns `true` when the caller should invoke `scroll_to_bottom()`.
    pub fn step(&mut self, cur_y: f32, max_y: f32, newest_turn_id: Option<&str>) -> bool {
        self.step_with_auto_follow(cur_y, max_y, newest_turn_id, true)
    }

    pub fn step_with_auto_follow(
        &mut self,
        cur_y: f32,
        max_y: f32,
        newest_turn_id: Option<&str>,
        allow_auto_follow: bool,
    ) -> bool {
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
        } else if allow_auto_follow
            && max_y > 1.0
            && cur_y > self.last_scroll_y + 0.5
            && (max_y - cur_y) <= 8.0
        {
            self.following = true;
        }
        self.last_scroll_y = cur_y;
        self.following
    }

    pub(super) fn sync_with_auto_follow(
        &mut self,
        scope: super::selectable_md::SelectionScope,
        scroll_handle: &gpui::ScrollHandle,
        newest_turn_id: Option<&str>,
        allow_auto_follow: bool,
        cx: &mut gpui::App,
    ) {
        let max_y = f32::from(scroll_handle.max_offset().y).abs();
        let cur_y = (-f32::from(scroll_handle.offset().y)).max(0.0);
        if self.step_with_auto_follow(cur_y, max_y, newest_turn_id, allow_auto_follow) {
            super::scroll_owner::TranscriptScrollOwner::apply_scroll_to_bottom(
                scope,
                scroll_handle,
                super::scroll_owner::ScrollWriteKind::FollowBottom,
                cx,
            );
        }
    }
}

/// Returns whether `slot` owns chat-level transient controls (Find bar, Overview) for `cid`.
/// When a split is active (even while temporarily collapsed), the pane bound to `active_chat_id`
/// owns them so collapsing/restoring a split never drops Find or Overview on the secondary pane.
pub(super) fn slot_owns_chat_controls(
    s: &WorkbenchState,
    slot: ChatSlot,
    cid: Option<&str>,
) -> bool {
    if slot == ChatSlot::Editor {
        true
    } else if s.split_chats.is_some() {
        cid.is_some() && s.active_chat_id.as_deref() == cid
    } else {
        slot == ChatSlot::Primary
    }
}

/// Applies the Find-bar open/close transition: focuses + selects all existing query text on open
/// (`W22-L6`), and clears transient Find state on close while leaving the scroll position intact
/// (consistent with clearing the query, `Y3`).
pub(super) fn sync_find_bar_visibility(
    pane: &mut ChatPane,
    open: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<ChatPane>,
) {
    if open && !pane.was_find_open {
        pane.find_has_jumped = false;
        pane.find_pending_enter_jump = false;
        pane.find_debounced_query = pane.find_input.read(cx).value().trim().to_lowercase();
        pane.find_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            let len = inp.text().len();
            if len > 0 {
                inp.set_selected_range(0..len, cx);
            }
        });
    } else if !open && pane.was_find_open {
        let scope = super::selectable_md::SelectionScope::ChatPane(
            super::selectable_md::ChatScopeSlot::from_tag(pane.slot.tag()),
        );
        super::scroll_owner::TranscriptScrollOwner::disarm_find_reveal(scope, cx);
        pane.find_debounce_task = None;
        pane.find_temp_expanded_turn = None;
        pane.find_has_jumped = false;
        pane.find_pending_enter_jump = false;
        pane.find_jump_nonce = 0;
    }
    pane.was_find_open = open;
}
