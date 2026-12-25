//! Return-to-origin-thread pill banner and turn-scroll helper for `ChatPane`.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::intent::session_event::SessionNoticeLevel;

use super::ChatPane;
use super::approval::latest_pending_permission_item;
use super::approval_card::render_request_card;
use super::approval_ui::pending_permission_count;
use super::earlier_turns::should_reattach_live_for_activity;
use super::earlier_turns_ui::{
    LoadEarlierRowProps, render_jump_to_latest_row, render_load_earlier_turns_row,
};
use super::finished_work::{centered_turn_slot, render_finished_work};
use super::image_cache::resolve_chronological_turn_media;
use super::outline_rail::render_outline_rail;
use super::pane_ops::slot_width;
use super::pending_turn::{
    chat_has_live_work, render_pending_send_turn, render_session_notices_strip,
};
pub(super) use super::retry_folding::LoadedChatBodyProps;
use super::retry_folding::{ChronologicalTurnsRenderArgs, render_chronological_turn_rows};
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner};
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::selection_overlay::wrap_chat_scroll_with_selection_scope;
use super::thread_links::render_thread_links;
use super::turn_window::render_turn_row;
use crate::back_button::BackButton;
use crate::state::{ChatScrollMemory, DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;

const SHRINKS_BEFORE_THE_REQUEST: f32 = 1_000_000.0;

pub(super) struct RenderLifecycleSync<'a> {
    pub(super) chat_id: Option<&'a str>,
    pub(super) slot_tag: &'a str,
    pub(super) revision: u64,
    pub(super) show_find: bool,
    pub(super) find_query: &'a str,
}

pub(super) fn sync_render_lifecycle(
    pane_ref: &mut ChatPane,
    sync: &RenderLifecycleSync<'_>,
    pane: &Entity<ChatPane>,
    window: &mut gpui::Window,
    cx: &mut Context<ChatPane>,
) {
    if pane_ref.state.read(cx).has_pending_visible_chat_loads() {
        pane_ref
            .state
            .update(cx, |s, cx| s.flush_pending_chat_loads(cx));
    }
    if pane_ref.last_chat_id.as_deref() != sync.chat_id {
        pane_ref.last_chat_id = sync.chat_id.map(str::to_owned);
        pane_ref.clear_transient_state(cx);
        pane_ref
            .approval_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
    }
    pane_ref
        .earlier_turns
        .flush_scroll_restore(&pane_ref.scroll_handle, pane, window);
    pane_ref.resize_anchor.sync_on_render(
        &pane_ref.scroll_handle,
        sync.slot_tag,
        pane_ref.follow_bottom.is_following(),
        pane,
        window,
        cx,
    );
    pane_ref
        .subagent_ctx
        .refresh(pane_ref.state.read(cx), sync.chat_id, sync.revision);
    let viewport_width = f32::from(window.viewport_size().width);
    let pane_width = pane_ref
        .resize_anchor
        .measured_width_px()
        .unwrap_or_else(|| slot_width(pane_ref.state.read(cx), pane_ref.slot, viewport_width).1);
    pane_ref.subagent_ctx.is_narrow = pane_width < 560.0;
    pane_ref.dismiss_composer_if_scrolled_out(cx);
    pane_ref.sync_pending_approval_state(sync.chat_id, window, cx);
    if sync.show_find {
        pane_ref.sync_find_cache(sync.chat_id, sync.revision, sync.find_query, cx);
        pane_ref.flush_pending_find_enter_jump(cx);
    } else {
        pane_ref.find_matches.clear();
        pane_ref.find_match_items.clear();
        pane_ref.find_cache_key = None;
        pane_ref.find_parse_cache.clear();
    }
}

pub(super) fn render_loaded_chat_body(
    pane_ref: &mut ChatPane,
    props: &LoadedChatBodyProps<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
    window: &mut gpui::Window,
    cx: &mut Context<ChatPane>,
) -> AnyElement {
    let (chat_id, active_pid) = (props.chat_id, props.active_pid);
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
    pane_ref.sync_artifact_card_cache(chat_id, active_pid, cx);
    let restored_scroll = TranscriptScrollOwner::sync_chat_scroll_memory(
        scope,
        chat_id,
        &pane_ref.scroll_handle,
        &mut pane_ref.follow_bottom,
        pane,
        window,
        cx,
    );
    let jumped_to_turn = TranscriptScrollOwner::consume_pending_scroll_to_turn(
        pane_ref, chat_id, scope, pane, window, cx,
    );
    if !restored_scroll && !jumped_to_turn && !pane_ref.earlier_turns.has_newer_unloaded() {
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
    let pending_count = chat
        .filter(|_| pending_approval.is_some())
        .map_or(0, pending_permission_count);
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
            if this.selection.composer.is_some() {
                cx.notify();
            }
        }))
        .py(px(20.0))
        .gap(px(20.0));
    let mut scroll_child_count = 0usize;
    let mut drawn_frame = None;
    if let Some(chat) = chat {
        let show_load_more = pane_ref.earlier_turns.has_load_button(&chat.page);
        if show_load_more {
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
        pane_ref.turn_window.first_row = scroll_child_count;
        let mut turn_frame = pane_ref.turn_window.begin(
            scope,
            &pane_ref.scroll_handle,
            state_snap.transcript_display,
            jumped_to_turn,
            window,
            cx,
        );
        let turn_rows = render_chronological_turn_rows(
            pane_ref,
            &ChronologicalTurnsRenderArgs {
                chat,
                chat_key,
                state_snap,
                media: &media,
                props,
                chat_running,
                has_pending_send: pending_send.is_some(),
                cx,
            },
            &mut turn_frame,
            palette,
            pane,
        );
        drawn_frame = Some(turn_frame);
        for (turn_id, turn_el) in turn_rows {
            scroll_child_count += 1;
            scroll = scroll.child(render_turn_row(turn_id, turn_el, cx));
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
    if let Some(chat) = chat.filter(|_| !chat_running)
        && !pane_ref.earlier_turns.has_newer_unloaded()
        && let Some(finished) =
            render_finished_work(state_snap, &pane_ref.state, chat, slot_tag, palette)
    {
        scroll_child_count += 1;
        scroll = scroll.child(centered_turn_slot(finished));
    }
    if let Some(pending) = pending_send {
        scroll_child_count += 1;
        scroll = scroll.child(centered_turn_slot(render_pending_send_turn(
            pane_ref,
            pending,
            state_snap.harness_for_chat(chat_key),
            chat_id,
            props.shimmer_phase,
            palette,
            pane,
        )));
    }
    if let Some(cid) = chat_id
        && let Some(links) = render_thread_links(cid, &pane_ref.state, state_snap, palette)
    {
        scroll_child_count += 1;
        scroll = scroll.child(centered_turn_slot(links));
    }
    pane_ref.resize_anchor.set_child_count(scroll_child_count);
    let visible_notices: Vec<_> = chat
        .map(|c| {
            c.page
                .session_notices
                .iter()
                .filter(|n| {
                    !n.diagnostic
                        && !(n.level == SessionNoticeLevel::Info && n.usage_limit.is_some())
                        && (!(n.text.as_str())
                            .starts_with(sage_acp_core::CODEX_REFUSES_EDITS_START)
                            || state_snap.codex_refuses_edits_in(chat_key))
                        && (n.text.as_str())
                            .strip_suffix(crate::runtime::FORGETS_EARLIER_MESSAGES)
                            .is_none_or(|name| {
                                (state_snap.harness_for_chat(chat_key))
                                    .is_none_or(|harness| harness.name == name)
                            })
                })
                .collect()
        })
        .unwrap_or_default();
    let scroll_area = div()
        .relative()
        .size_full()
        .child(scroll)
        .children(render_outline_rail(
            pane_ref, state_snap, chat, pane, palette,
        ))
        .vertical_scrollbar(&pane_ref.scroll_handle)
        .into_any_element();
    let body =
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .min_h_0()
                    .w_full()
                    .map(|transcript| match pending_approval {
                        Some(_) => transcript.flex_shrink(SHRINKS_BEFORE_THE_REQUEST),
                        None => transcript.flex_1(),
                    })
                    .child(wrap_chat_scroll_with_selection_scope(
                        pane_ref,
                        chat_id,
                        scroll_area,
                        palette,
                        cx,
                    )),
            )
            .when(!visible_notices.is_empty(), |col| {
                col.child(render_session_notices_strip(&visible_notices, palette))
            })
            .children(pending_approval.and_then(|item| {
                render_request_card(pane_ref, item, pending_count, pane, palette, cx)
            }))
            .when(pending_approval.is_some(), |column| {
                column.child(div().flex_1())
            })
            .child(pane_ref.composer.clone())
            .into_any_element();
    if let Some(frame) = drawn_frame {
        pane_ref.turn_window.finish(frame, cx);
    }
    body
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
