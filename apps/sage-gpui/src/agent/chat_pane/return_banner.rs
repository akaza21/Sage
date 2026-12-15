//! Return-to-origin-thread pill banner and turn-scroll helper for `ChatPane`.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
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
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner};
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::selection_overlay::wrap_chat_scroll_with_selection_scope;
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use super::user_bubble::render_pending_followup_bubble;
use crate::back_button::BackButton;
use crate::state::{ChatScrollMemory, DRAFT_CHAT_KEY, LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct LoadedChatBodyProps<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<&'a str>,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
}

fn centered_turn_slot(child: impl IntoElement) -> gpui::Div {
    div()
        .flex_shrink_0()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .child(child)
}

pub(super) fn render_loaded_chat_body(
    pane_ref: &mut ChatPane,
    props: &LoadedChatBodyProps<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
    window: &mut gpui::Window,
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
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let chat_key = chat_id.unwrap_or(DRAFT_CHAT_KEY);
    let newest_turn_id = {
        let state_snap = pane_ref.state.read(cx);
        let chat = chat_id.and_then(|id| state_snap.chat_pages.get(id));
        let pending_send = state_snap.pending_send_turns.get(chat_key);
        let has_pending = pending_send.is_some();
        let cur_has_live = chat.is_some_and(chat_has_live_work);
        let cur_live_id = chat
            .and_then(|c| c.page.turns.as_slice().first())
            .map(|t| t.id.as_str().to_owned());
        let newest = pending_send
            .map(|p| p.client_intent_id.clone())
            .or_else(|| cur_live_id.clone());
        let should_reattach = should_reattach_live_for_activity(
            pane_ref.earlier_turns.has_newer_unloaded(),
            pane_ref.had_pending_send,
            has_pending,
            pane_ref.last_live_turn_id.as_deref(),
            cur_live_id.as_deref(),
            cur_has_live,
        );
        pane_ref.had_pending_send = has_pending;
        pane_ref.last_live_turn_id = cur_live_id;
        if should_reattach {
            pane_ref.earlier_turns.clear();
            pane_ref.follow_bottom.reset();
            TranscriptScrollOwner::apply_scroll_to_bottom(
                scope,
                &pane_ref.scroll_handle,
                ScrollWriteKind::ExplicitJump,
                cx,
            );
        }
        newest
    };
    let media = resolve_chronological_turn_media(pane_ref, chat_id, active_pid, cx);
    let restored_scroll = TranscriptScrollOwner::sync_chat_scroll_memory(
        scope,
        chat_id,
        &pane_ref.scroll_handle,
        &mut pane_ref.follow_bottom,
        pane,
        window,
        cx,
    );
    if !restored_scroll && !pane_ref.earlier_turns.has_newer_unloaded() {
        pane_ref.follow_bottom.sync_with_auto_follow(
            scope,
            &pane_ref.scroll_handle,
            newest_turn_id.as_deref(),
            !pane_ref.resize_anchor.is_restore_pending(),
            cx,
        );
    }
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
        .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, window, cx| {
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(this.slot.tag()));
            TranscriptScrollOwner::note_user_scroll(scope, ev, cx);
            this.resize_anchor.cancel_pending_restore(scope, cx);
            if let Some(cid) = this.last_chat_id.as_deref() {
                ChatScrollMemory::record(
                    cid,
                    f32::from(this.scroll_handle.offset().y),
                    this.follow_bottom.is_following(),
                    cx,
                );
            }
            let pane_ent = cx.entity();
            this.resize_anchor
                .schedule_capture_after_scroll(&pane_ent, window);
            this.maybe_load_on_scroll(cx);
        }))
        .py(px(20.0))
        .gap(px(20.0));
    let mut scroll_child_count = 0usize;
    pane_ref.scroll_turn_offset = 0;
    if let Some(chat) = chat {
        let show_load_more = pane_ref.earlier_turns.has_load_button(&chat.page);
        if show_load_more {
            pane_ref.scroll_turn_offset = 1;
            scroll_child_count += 1;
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
            let turn_harness = chat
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
                .or_else(|| state_snap.harness_for_chat(chat_key));
            let turn_harness_id = turn_harness.map(|h| h.id.as_str());
            let turn_harness_brand = turn_harness.and_then(|h| h.brand).or(harness_brand);
            let turn_harness_name = turn_harness.map(|h| h.name.as_str());
            let turn_dbg_id = proj.id.as_str().to_owned();
            scroll_child_count += 1;
            scroll = scroll.child(
                centered_turn_slot(render_turn(
                    pane_ref,
                    vm,
                    proj,
                    &TurnRenderCtx {
                        chat_id,
                        harness_id: turn_harness_id,
                        harness_brand: turn_harness_brand,
                        harness_display_name: turn_harness_name,
                        chat_running,
                        is_latest_turn: from_newest_page
                            && display_idx + 1 == total_turns
                            && pending_send.is_none(),
                        read_only: false,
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
                ))
                .debug_selector(move || format!("turn-row-{turn_dbg_id}")),
            );
            base_item_idx += proj.items.as_slice().len();
        }
        if pane_ref.earlier_turns.has_newer_unloaded() {
            scroll_child_count += 1;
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
        scroll_child_count += 1;
        scroll = scroll.child(centered_turn_slot(render_pending_send_turn(
            pane_ref,
            pending,
            chat_id,
            props.shimmer_phase,
            palette,
            pane,
        )));
    }
    if let Some(cid) = chat_id {
        for pending in state_snap.queued_prompts_for(cid) {
            scroll_child_count += 1;
            scroll = scroll.child(centered_turn_slot(render_pending_followup_bubble(
                pending,
                cid,
                slot_tag,
                chat_running,
                pane_ref.state.clone(),
                palette,
            )));
        }
    }
    pane_ref.resize_anchor.set_child_count(scroll_child_count);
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
    let row_hov = palette.row_hover;
    let label = format!("Return to {origin_title}");
    let tip = label.clone();

    h_flex()
        .h(px(36.0))
        .px(px(14.0))
        .gap(px(8.0))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            BackButton::new("return-to-origin-thread", label, *palette)
                .max_w_px(260.0)
                .tooltip(tip)
                .on_click(move |_, _, cx| {
                    ret_st.update(cx, |s, cx| s.return_to_origin_thread(cx));
                }),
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
