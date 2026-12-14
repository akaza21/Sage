//! Return-to-origin-thread pill banner and turn-scroll helper for `ChatPane`.

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::HarnessBrand;

use super::ChatPane;
use super::approval::latest_pending_permission_item;
use super::approval_card::render_docked_approval_card;
use super::approval_ui::pending_permission_count;
use super::earlier_turns::should_reattach_live_for_activity;
use super::earlier_turns_ui::{
    LoadEarlierRowProps, render_jump_to_latest_row, render_load_earlier_turns_row,
};
use super::header::FindMatch;
use super::image_cache::resolve_chronological_turn_media;
use super::pending_turn::{render_pending_send_turn, render_session_notices_strip};
use super::selection_overlay::wrap_chat_scroll_with_selection_scope;
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use super::user_bubble::render_pending_followup_bubble;
use crate::state::{DRAFT_CHAT_KEY, LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct LoadedChatBodyProps<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<&'a str>,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
}

pub(super) fn render_loaded_chat_body(
    pane_ref: &mut ChatPane,
    props: &LoadedChatBodyProps<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
    cx: &mut Context<ChatPane>,
) -> AnyElement {
    let (chat_id, harness_brand, active_pid, active_find, find_query) = (
        props.chat_id,
        props.harness_brand,
        props.active_pid,
        props.active_find,
        props.find_query,
    );
    let slot_tag = pane_ref.slot.tag();
    let chat_key = chat_id.unwrap_or(DRAFT_CHAT_KEY);
    {
        let state_snap = pane_ref.state.read(cx);
        let chat = chat_id.and_then(|id| state_snap.chat_pages.get(id));
        let has_pending = state_snap.pending_send_turns.contains_key(chat_key);
        let cur_has_live = chat.is_some_and(chat_has_live_work);
        let cur_live_id = chat
            .and_then(|c| c.page.turns.as_slice().first())
            .map(|t| t.id.as_str().to_owned());
        if should_reattach_live_for_activity(
            pane_ref.earlier_turns.has_newer_unloaded(),
            pane_ref.had_pending_send,
            has_pending,
            pane_ref.last_live_turn_id.as_deref(),
            cur_live_id.as_deref(),
            cur_has_live,
        ) {
            pane_ref.earlier_turns.clear();
            pane_ref.follow_bottom.reset();
            pane_ref.scroll_handle.scroll_to_bottom();
        }
        pane_ref.had_pending_send = has_pending;
        pane_ref.last_live_turn_id = cur_live_id;
    }
    let media = resolve_chronological_turn_media(pane_ref, chat_id, active_pid, cx);
    let state_snap = pane_ref.state.read(cx);
    let chat = chat_id.and_then(|id| state_snap.chat_pages.get(id));
    let pending_send = state_snap.pending_send_turns.get(chat_key);
    if chat.is_none() && pending_send.is_none() {
        return div().into_any_element();
    }
    let chat_running =
        pending_send.is_some() || chat.is_some_and(|c| c.view.cancellable_turn_id.is_some());
    let pending_approval = chat.and_then(latest_pending_permission_item);
    let pending_count = if pending_approval.is_some() {
        chat.map_or(0, pending_permission_count)
    } else {
        0
    };
    let mut scroll = v_flex()
        .id(SharedString::from(format!("chat-scroll-{slot_tag}")))
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&pane_ref.scroll_handle)
        .on_scroll(cx.listener(|this, _, _, cx| {
            this.maybe_load_on_scroll(cx);
        }))
        .py(px(20.0))
        .gap(px(20.0));
    let newest_turn_id = pending_send
        .map(|p| p.client_intent_id.as_str())
        .or_else(|| chat.and_then(|c| c.page.turns.as_slice().first().map(|t| t.id.as_str())));
    if !pane_ref.earlier_turns.has_newer_unloaded() {
        pane_ref
            .follow_bottom
            .sync(&pane_ref.scroll_handle, newest_turn_id);
    }
    pane_ref.scroll_turn_offset = 0;
    if let Some(chat) = chat {
        let show_load_more = pane_ref.earlier_turns.has_load_button(&chat.page);
        if show_load_more {
            pane_ref.scroll_turn_offset = 1;
            let next_cur = pane_ref.earlier_turns.effective_next_cursor(&chat.page);
            scroll = scroll.child(render_load_earlier_turns_row(
                LoadEarlierRowProps {
                    slot_tag,
                    loading: pane_ref.earlier_turns.loading,
                    load_error: pane_ref.earlier_turns.load_error.as_deref(),
                    project_id: chat.page.project_id.as_str().to_owned(),
                    chat_id: chat.page.chat_id.as_str().to_owned(),
                    cursor: next_cur,
                },
                pane,
                palette,
            ));
        }
        let chrono_turns = pane_ref.earlier_turns.chronological_turns(chat);
        let total_turns = chrono_turns.len();
        let mut base_item_idx = 0usize;
        for (display_idx, (vm, proj, from_newest_page)) in chrono_turns.into_iter().enumerate() {
            let viewed_images = &media.viewed_images[display_idx];
            let resolved_images = &media.resolved_images[display_idx];
            let resolved_attachments = &media.attachments[display_idx];
            let resolved_attachment_names = &media.attachment_names[display_idx];
            let turn_harness_name = chat
                .page
                .sessions
                .as_slice()
                .iter()
                .find(|s| s.id == proj.session_id)
                .and_then(|s| {
                    crate::state::resolve_harness_id_for_binding(
                        &state_snap.harnesses,
                        s.binding_id.as_str(),
                    )
                })
                .and_then(|hid| state_snap.harnesses.iter().find(|h| h.id == hid))
                .or_else(|| state_snap.harness_for_chat(chat_key))
                .map(|h| h.name.as_str());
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
                            harness_display_name: turn_harness_name,
                            chat_running,
                            is_latest_turn: from_newest_page
                                && display_idx + 1 == total_turns
                                && pending_send.is_none(),
                            base_item_idx,
                            active_find,
                            find_query,
                            shimmer_phase: props.shimmer_phase,
                            transcript_display: state_snap.transcript_display,
                            viewed_images,
                            resolved_images,
                            resolved_attachments,
                            resolved_attachment_names,
                            turn_items: proj.items.as_slice(),
                        },
                        palette,
                        pane,
                    )),
            );
            base_item_idx += proj.items.as_slice().len();
        }
        if pane_ref.earlier_turns.has_newer_unloaded() {
            scroll = scroll.child(render_jump_to_latest_row(
                slot_tag,
                pane_ref.earlier_turns.loading_newer,
                pane_ref.earlier_turns.load_newer_error.as_deref(),
                pane,
                palette,
            ));
        }
    }
    if let Some(pending) = pending_send {
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .w_full()
                .max_w(px(744.0))
                .mx_auto()
                .px(px(16.0))
                .child(render_pending_send_turn(
                    pane_ref,
                    pending,
                    chat_id,
                    props.shimmer_phase,
                    palette,
                    pane,
                )),
        );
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
        .map(|c| {
            c.page
                .session_notices
                .iter()
                .filter(|n| {
                    !n.diagnostic
                        && !(n.level
                            == sage_acp_protocol::intent::session_event::SessionNoticeLevel::Info
                            && n.usage_limit.is_some())
                })
                .collect()
        })
        .unwrap_or_default();
    let scroll_area = div()
        .relative()
        .size_full()
        .child(scroll)
        .vertical_scrollbar(&pane_ref.scroll_handle)
        .into_any_element();
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(wrap_chat_scroll_with_selection_scope(
            pane_ref,
            chat_id,
            scroll_area,
            palette,
            cx,
        ))
        .when(!visible_notices.is_empty(), |col| {
            col.child(render_session_notices_strip(&visible_notices, palette))
        })
        .when_some(pending_approval, |col, item| {
            col.child(render_docked_approval_card(
                pane_ref,
                item,
                pending_count,
                pane,
                palette,
            ))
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
    viewport_h: f32,
    palette: SagePalette,
    cx: &App,
) -> AnyElement {
    let scrim_st = state.clone();
    let close_st = state.clone();
    let max_h_px = (viewport_h - 104.0).clamp(220.0, 560.0);
    let pop = crate::shell::render_overview_popover(
        state,
        palette,
        max_h_px,
        move |_, _, cx| {
            close_st.update(cx, |st, cx| st.dismiss_overview_for_active_turn(cx));
        },
        cx,
    );
    let scrim_bg = gpui::hsla(0.0, 0.0, 0.0, if palette.is_dark { 0.16 } else { 0.06 });
    div()
        .id(SharedString::from(format!("overview-scrim-{slot_tag}")))
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(scrim_bg)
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
                .max_w(relative(0.94))
                .occlude()
                .child(pop),
        )
        .into_any_element()
}
