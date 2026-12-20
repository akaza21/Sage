//! Read-only Subagent transcript view (`F2`, `U1`, `U3`, `PR-16b` R3/R6).
//!
//! Renders native child snapshots AND live Sage-run child `AcpChatPage`s through the same
//! `render_turn` pipeline as a normal chat, with an "Open as chat" action on Sage-run tabs
//! (honoring max 2 center panes / never auto-split).

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollDelta, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use sage_ui_model::{ChatViewModelCache, HarnessMark, SubagentOrigin};

use super::ChatPane;
use super::earlier_turns::compute_scroll_offset_after_top_change;
use super::subagent_project::{
    CacheKey, cached_projection, load_earlier_subagent_page, snapshot_key,
};
use super::subagent_row::render_subagent_status_chip;
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use crate::state::SubagentTranscriptView;
use crate::theme::{SagePalette, harness_mark};

const SUBAGENT_TOP_LOAD_PX: f32 = 160.0;

/// Renders the active right-pane Subagent tab (`ChatSlot::RightSubagent`) through the same
/// read-only transcript view as the center breadcrumb stack, with its own scroll and paging cache.
pub(super) fn render_right_pane_subagent(
    pane_ref: &ChatPane,
    pane: &Entity<ChatPane>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (view, palette) = {
        let s = pane_ref.state.read(cx);
        let view = match s.right_pane_lens {
            crate::state::RightPaneLens::Subagent(id) => s.right_pane_subagents.get(id).cloned(),
            _ => None,
        };
        (view, s.palette())
    };
    let body = view.map_or_else(
        || div().into_any_element(),
        |v| render_subagent_transcript_view(pane_ref, &v, pane, &palette, window, cx),
    );
    v_flex()
        .id("right-pane-subagent")
        .debug_selector(|| "right-pane-subagent".into())
        .size_full()
        .child(body)
        .into_any_element()
}

fn render_sagerun_header_bar(
    view: &SubagentTranscriptView,
    state: &Entity<crate::state::WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let tip = view.identity.tooltip();
    let model = view.identity.model_display_name.clone();
    let open_st = state.clone();
    let project_id = view.project_id.clone();
    let parent_id = view.parent_chat_id.clone();
    let child_id = view.child_thread_id.clone();
    let hover = palette.row_hover;

    h_flex()
        .id(SharedString::from(format!(
            "subagent-sagerun-hdr-{}",
            view.child_thread_id
        )))
        .flex_shrink_0()
        .h(px(36.0))
        .px(px(12.0))
        .gap(px(8.0))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(harness_mark(&view.identity.mark, 14.0, palette))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .child(view.role_label.clone()),
        )
        .when_some(model, |bar, m| {
            bar.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(150.0))
                    .truncate()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .child(m),
            )
        })
        .child(render_subagent_status_chip(
            format!("sub-hdr-chip-{}", view.child_thread_id),
            view.ui_state,
            view.state_reason.as_deref(),
            view.stalled,
            None,
            palette,
        ))
        .when_some(project_id, |bar, pid| {
            bar.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "subagent-open-as-chat-{}",
                        view.child_thread_id
                    )))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(palette.fill_soft)
                    .border_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_secondary)
                    .on_click(move |_, _, cx| {
                        open_st.update(cx, |s, cx| {
                            s.open_sagerun_subthread_as_chat(&pid, &parent_id, &child_id, cx);
                        });
                    })
                    .child("Open as chat"),
            )
        })
        .into_any_element()
}

/// Renders the full read-only subagent conversation transcript inside `ChatPane` (`F2`, `U1`, `U3`),
/// using the exact same `render_turn` pipeline as a normal chat (no composer).
pub(super) fn render_subagent_transcript_view(
    pane_ref: &ChatPane,
    view: &SubagentTranscriptView,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let transcript_display = pane_ref.state.read(cx).transcript_display;
    let harness_display_name = Some(view.identity.harness_display_name.as_str());
    let harness_brand = match view.identity.mark {
        HarnessMark::Brand(b) => Some(b),
        HarnessMark::Monogram { .. } => None,
    };

    let mut body = v_flex()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .py(px(20.0))
        .gap(px(20.0));
    let mut scroll_handle = ScrollHandle::new();
    let mut auto_load_key: Option<CacheKey> = None;

    if view.loading && view.snapshot.is_none() && view.sagerun_page.is_none() {
        body = body.child(
            div()
                .py(px(16.0))
                .child(crate::loading::render_list_skeleton(
                    SharedString::from(format!("subagent-load-sk-{slot_tag}")),
                    4,
                    *palette,
                    true,
                )),
        );
    } else if let Some(err) = view.error.as_deref() {
        body = body.child(
            div()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(err.to_owned()),
        );
    } else if let Some(page) = view.sagerun_page.as_ref() {
        let mut cache = ChatViewModelCache::new();
        let vm = cache.apply_page(page).clone();
        let turns: Vec<_> = vm
            .turns
            .iter()
            .zip(page.turns.as_slice().iter())
            .rev()
            .collect();
        let total = turns.len();
        if total == 0 {
            body = body.child(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child("This subagent has no recorded turns yet."),
            );
        } else {
            let mut base_item_idx = 0usize;
            for (idx, (tvm, proj)) in turns.into_iter().enumerate() {
                let turn_sel = format!("sub-turn-row-{}", proj.id.as_str());
                body = body.child(
                    div()
                        .id(SharedString::from(turn_sel.clone()))
                        .debug_selector(move || turn_sel.clone())
                        .child(render_turn(
                            pane_ref,
                            tvm,
                            proj,
                            &TurnRenderCtx {
                                chat_id: Some(view.child_thread_id.as_str()),
                                harness_id: view.identity.harness_id.as_deref(),
                                harness_brand,
                                harness_display_name,
                                chat_running: view.ui_state.is_running_pulse(),
                                is_latest_turn: idx + 1 == total,
                                read_only: true,
                                auth_recovered: false,
                                hide_user_bubble: false,
                                base_item_idx,
                                active_find: None,
                                find_query: None,
                                shimmer_phase: 0.0,
                                transcript_display,
                                turn_actions: super::turn_actions::TurnMessageActions::default(),
                                viewed_images: &[],
                                resolved_images: &[],
                                resolved_attachments: &[],
                                resolved_attachment_names: &[],
                                turn_items: proj.items.as_slice(),
                            },
                            None,
                            palette,
                            pane,
                        )),
                );
                base_item_idx += proj.items.as_slice().len();
            }
        }
    } else if let Some(snap) = view.snapshot.as_ref() {
        let key = snapshot_key(slot_tag, view, snap);
        let (projected, visible_chunks, handle, pending_anchor) =
            cached_projection(slot_tag, view, snap, cx);
        scroll_handle = handle.clone();
        if let Some((prev_max, prev_off)) = pending_anchor {
            let restore_handle = handle.clone();
            window.on_next_frame(move |_, _| {
                let new_max = f32::from(restore_handle.max_offset().y).abs();
                let next_y = compute_scroll_offset_after_top_change(prev_max, new_max, prev_off);
                let cur = restore_handle.offset();
                restore_handle.set_offset(point(cur.x, px(next_y)));
            });
        }
        let total = projected.chunks.len();
        if total == 0 {
            body = body.child(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child("This subagent has no recorded turns yet."),
            );
        } else {
            let start = total.saturating_sub(visible_chunks.max(1));
            if start > 0 {
                auto_load_key = Some(key.clone());
                let key_click = key;
                let pane_click = pane.clone();
                let hover = palette.row_hover;
                body = body.child(
                    h_flex()
                        .id("subagent-load-earlier")
                        .debug_selector(|| "subagent-load-earlier".into())
                        .h(px(30.0))
                        .px(px(12.0))
                        .mx_auto()
                        .rounded(px(8.0))
                        .bg(palette.subcard)
                        .border_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .text_size(px(12.0))
                        .text_color(palette.text_secondary)
                        .on_click(move |_, _, cx| {
                            load_earlier_subagent_page(&key_click, &pane_click, cx);
                        })
                        .child(format!("Load earlier turns ({start} earlier)")),
                );
            }
            let mut base_item_idx = 0usize;
            for (idx, (vm, proj)) in projected.chunks.iter().enumerate().skip(start) {
                let turn_sel = format!("sub-turn-row-{}", proj.id.as_str());
                body = body.child(
                    div()
                        .id(SharedString::from(turn_sel.clone()))
                        .debug_selector(move || turn_sel.clone())
                        .child(render_turn(
                            pane_ref,
                            vm,
                            proj,
                            &TurnRenderCtx {
                                chat_id: Some(view.parent_chat_id.as_str()),
                                harness_id: view.identity.harness_id.as_deref(),
                                harness_brand,
                                harness_display_name,
                                chat_running: false,
                                is_latest_turn: idx + 1 == total,
                                read_only: true,
                                auth_recovered: false,
                                hide_user_bubble: false,
                                base_item_idx,
                                active_find: None,
                                find_query: None,
                                shimmer_phase: 0.0,
                                transcript_display,
                                turn_actions: super::turn_actions::TurnMessageActions::default(),
                                viewed_images: &[],
                                resolved_images: &[],
                                resolved_attachments: &[],
                                resolved_attachment_names: &[],
                                turn_items: proj.items.as_slice(),
                            },
                            None,
                            palette,
                            pane,
                        )),
                );
                base_item_idx += proj.items.as_slice().len();
            }
        }
        if projected.skipped_items > 0 {
            body = body.child(
                div()
                    .debug_selector(|| "subagent-skipped-items-notice".into())
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child(format!(
                        "{} more items could not be displayed.",
                        projected.skipped_items
                    )),
            );
        }
        if snap.retention_limited {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Earlier subagent turns were trimmed to stay within retention bounds."),
            );
        }
    }

    let sh_scroll = scroll_handle.clone();
    let pane_scroll = pane.clone();
    let scroll = v_flex()
        .id("subagent-transcript-scroll")
        .debug_selector(|| "subagent-transcript-scroll".into())
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&scroll_handle)
        .on_scroll(move |ev: &ScrollEvent, _, cx| {
            let dy = match ev.delta {
                ScrollDelta::Lines(pt) => pt.y * 48.0,
                ScrollDelta::Pixels(pt) => f32::from(pt.y),
            };
            if dy > 0.0
                && let Some(ref key) = auto_load_key
                && f32::from(sh_scroll.offset().y).abs() <= SUBAGENT_TOP_LOAD_PX
            {
                load_earlier_subagent_page(key, &pane_scroll, cx);
            }
        })
        .child(body);

    v_flex()
        .size_full()
        .when(view.identity.origin == SubagentOrigin::SageRun, |wrap| {
            wrap.child(render_sagerun_header_bar(view, &pane_ref.state, palette))
        })
        .child(scroll)
        .into_any_element()
}
