//! Return-to-origin-thread pill banner and turn-scroll helper for `ChatPane`.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, Image, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::HarnessBrand;

use super::ChatPane;
use super::approval::latest_pending_permission_item;
use super::approval_card::render_docked_approval_card;
use super::images_strip::{collect_turn_images, resolve_cached_image};
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use super::user_bubble::render_pending_followup_bubble;
use crate::agent::resolve_slot_chat_id;
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct LoadedChatBodyProps<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<&'a str>,
    pub active_item_idx: Option<usize>,
    pub shimmer_phase: f32,
}

pub(super) fn render_loaded_chat_body(
    pane_ref: &mut ChatPane,
    props: &LoadedChatBodyProps<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
    cx: &mut Context<ChatPane>,
) -> AnyElement {
    let (chat_id, harness_brand, active_pid, active_item_idx) = (
        props.chat_id,
        props.harness_brand,
        props.active_pid,
        props.active_item_idx,
    );
    let slot_tag = pane_ref.slot.tag();
    let per_turn_images: Vec<Vec<_>> = {
        let s = pane_ref.state.read(cx);
        let Some(chat) = chat_id.and_then(|id| s.chat_pages.get(id)) else {
            return div().into_any_element();
        };
        chat.view
            .turns
            .iter()
            .zip(chat.page.turns.as_slice().iter())
            .rev()
            .map(|(vm, proj)| {
                collect_turn_images(proj.items.as_slice(), vm.attachment_item_ids.as_slice())
            })
            .collect()
    };
    let per_turn_resolved: Vec<Vec<Option<Arc<Image>>>> = per_turn_images
        .iter()
        .map(|imgs| {
            imgs.iter()
                .map(|img_item| resolve_cached_image(pane_ref, img_item, active_pid, cx))
                .collect()
        })
        .collect();
    let state_snap = pane_ref.state.read(cx);
    let Some(chat) = chat_id.and_then(|id| state_snap.chat_pages.get(id)) else {
        return div().into_any_element();
    };
    let chat_running = chat.view.cancellable_turn_id.is_some();
    let pending_approval = latest_pending_permission_item(chat);
    let mut scroll = v_flex()
        .id(SharedString::from(format!("chat-scroll-{slot_tag}")))
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&pane_ref.scroll_handle)
        .py(px(20.0))
        .gap(px(20.0));
    let total_turns = chat.view.turns.len();
    let newest_turn_id = chat.page.turns.as_slice().first().map(|t| t.id.as_str());
    pane_ref
        .follow_bottom
        .sync(&pane_ref.scroll_handle, newest_turn_id);
    let mut base_item_idx = 0usize;
    for (display_idx, (vm, proj)) in chat
        .view
        .turns
        .iter()
        .zip(chat.page.turns.as_slice().iter())
        .rev()
        .enumerate()
    {
        let viewed_images = &per_turn_images[display_idx];
        let resolved_images = &per_turn_resolved[display_idx];
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .w_full()
                .max_w(px(744.0))
                .mx_auto()
                .px(px(16.0))
                .child(render_turn(
                    pane_ref,
                    vm,
                    proj,
                    &TurnRenderCtx {
                        chat_id,
                        harness_brand,
                        chat_running,
                        is_latest_turn: display_idx + 1 == total_turns,
                        base_item_idx,
                        active_item_idx,
                        shimmer_phase: props.shimmer_phase,
                        viewed_images,
                        resolved_images,
                    },
                    palette,
                    pane,
                )),
        );
        base_item_idx += proj.items.as_slice().len();
    }
    if let Some(cid) = chat_id {
        for pending in state_snap.queued_prompts_for(cid) {
            scroll = scroll.child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .max_w(px(744.0))
                    .mx_auto()
                    .px(px(16.0))
                    .child(render_pending_followup_bubble(
                        pending,
                        cid,
                        slot_tag,
                        chat_running,
                        pane_ref.state.clone(),
                        palette,
                    )),
            );
        }
    }
    let visible_notices: Vec<_> = chat
        .page
        .session_notices
        .iter()
        .filter(|n| {
            !n.diagnostic
                && !(n.level == sage_acp_protocol::intent::session_event::SessionNoticeLevel::Info
                    && n.usage_limit.is_some())
        })
        .collect();
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(scroll)
                .vertical_scrollbar(&pane_ref.scroll_handle),
        )
        .when(!visible_notices.is_empty(), |col| {
            let mut strip = v_flex()
                .w_full()
                .max_w(px(744.0))
                .mx_auto()
                .px(px(20.0))
                .pb(px(4.0))
                .gap(px(4.0));
            for notice in visible_notices.iter().rev().take(3) {
                let tone = match notice.level {
                    sage_acp_protocol::intent::session_event::SessionNoticeLevel::Error => {
                        palette.danger
                    }
                    sage_acp_protocol::intent::session_event::SessionNoticeLevel::Warning => {
                        palette.warning
                    }
                    sage_acp_protocol::intent::session_event::SessionNoticeLevel::Info => {
                        palette.text_muted
                    }
                };
                strip = strip.child(
                    h_flex()
                        .px(px(10.0))
                        .py(px(5.0))
                        .gap(px(7.0))
                        .items_center()
                        .rounded(px(8.0))
                        .bg(palette.subcard)
                        .border_1()
                        .border_color(palette.hairline)
                        .child(div().size(px(6.0)).rounded_full().bg(tone).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(11.5))
                                .text_color(palette.text_secondary)
                                .child(notice.text.as_str().to_owned()),
                        ),
                );
            }
            col.child(strip)
        })
        .when_some(pending_approval, |col, item| {
            col.child(render_docked_approval_card(pane_ref, item, pane, palette))
        })
        .child(pane_ref.composer.clone())
        .into_any_element()
}

pub(super) fn render_return_thread_banner(
    origin_title: String,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let ret_st = state.clone();
    let dis_st = state.clone();
    let row_sel = palette.row_selected;
    let row_hov = palette.row_hover;

    h_flex()
        .h(px(34.0))
        .px(px(14.0))
        .gap(px(8.0))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .id("return-to-origin-thread")
                .debug_selector(|| "return-to-origin-thread".into())
                .h(px(24.0))
                .px(px(8.0))
                .gap(px(5.0))
                .items_center()
                .rounded(px(6.0))
                .bg(row_hov)
                .cursor_pointer()
                .hover(move |s| s.bg(row_sel))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    ret_st.update(cx, |s, cx| s.return_to_origin_thread(cx));
                })
                .child(
                    Icon::new(IconName::ArrowLeft)
                        .size(px(12.0))
                        .text_color(palette.text_primary),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_primary)
                        .child(format!("Return to {origin_title}")),
                ),
        )
        .child(div().flex_1())
        .child(
            h_flex()
                .id("dismiss-return-pill")
                .size(px(22.0))
                .rounded(px(5.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(row_hov))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    dis_st.update(cx, |s, cx| {
                        s.return_thread = None;
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(11.0))
                        .text_color(palette.text_muted),
                ),
        )
        .into_any_element()
}

pub(super) fn chat_has_live_work(chat: &LoadedChat) -> bool {
    chat.view.cancellable_turn_id.is_some()
        || chat.view.turns.iter().any(|t| {
            t.running || t.live_thought_id.is_some() || t.tool_rollups.iter().any(|r| r.live)
        })
}

pub(super) fn render_chat_overview_overlay(
    state: &Entity<WorkbenchState>,
    slot_tag: &str,
    palette: SagePalette,
    cx: &App,
) -> AnyElement {
    let scrim_st = state.clone();
    let close_st = state.clone();
    let pop = crate::shell::render_overview_popover(
        state,
        palette,
        move |_, _, cx| {
            close_st.update(cx, |st, cx| st.dismiss_overview_for_active_turn(cx));
        },
        cx,
    );
    div()
        .id(SharedString::from(format!("overview-scrim-{slot_tag}")))
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            scrim_st.update(cx, |st, cx| st.dismiss_overview_for_active_turn(cx));
        })
        .child(
            div()
                .id(SharedString::from(format!("overview-host-{slot_tag}")))
                .absolute()
                .top(px(8.0))
                .right(px(12.0))
                .occlude()
                .child(pop),
        )
        .into_any_element()
}

impl ChatPane {
    pub(super) fn sync_shimmer_timer(&mut self, live: bool, cx: &mut Context<Self>) {
        if live {
            if self.shimmer_task.is_none() {
                self.shimmer_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        let keep = this
                            .update(cx, |pane, cx| {
                                let s = pane.state.read(cx);
                                let cid = resolve_slot_chat_id(s, pane.slot);
                                let still_live = cid
                                    .as_deref()
                                    .and_then(|id| s.chat_pages.get(id))
                                    .is_some_and(chat_has_live_work);
                                if still_live {
                                    cx.notify();
                                } else {
                                    pane.shimmer_task = None;
                                }
                                still_live
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.shimmer_task = None;
        }
    }

    pub(super) fn clear_transient_state(&mut self) {
        self.expanded_thoughts.clear();
        self.expanded_prompts.clear();
        self.expanded_shells.clear();
        self.expanded_diffs.clear();
        self.expanded_tool_groups.clear();
        self.collapsed_live_tool_groups.clear();
        self.collapsed_image_strips.clear();
        self.image_cache.clear();
        self.image_cache_order.clear();
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.selected_approval_idx = 0;
        self.last_approval_request_id = None;
        self.follow_bottom.reset();
    }
}
