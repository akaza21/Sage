//! Read-only Subagent transcript view (`F2`, `U1`, `U3`, `PR-16b` R3/R6).
//!
//! Renders native child snapshots AND live Sage-run child `AcpChatPage`s through the same
//! `render_turn` pipeline as a normal chat, with an "Open as chat" action on Sage-run tabs
//! (honoring max 2 center panes / never auto-split).

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, ScrollDelta,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};
use sage_ui_model::HarnessMark;

use super::ChatPane;
use super::earlier_turns::compute_scroll_offset_after_top_change;
use super::finished_work::centered_turn_slot;
use super::message_marks::{MessageMarks, SPACE_ABOVE_MESSAGE, ShownTurn};
use super::subagent_center::{
    read_only_footer, subagent_actions, subagent_heading, subagent_tab_header,
};
use super::subagent_project::{
    CacheKey, cached_projection, load_earlier_subagent_page, snapshot_key,
};
use super::subagent_row::open_as_chat_button;
use super::turn::render_turn;
use super::turn_ctx::TurnRenderCtx;
use crate::state::{SAGERUN_PAGE_TURNS, SubagentTranscriptView};
use crate::theme::SagePalette;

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
    let in_center = pane_ref.slot != super::ChatSlot::RightSubagent;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut turn_rows: HashMap<String, usize> = HashMap::new();
    let mut snapshot_scroll: Option<ScrollHandle> = None;
    let mut auto_load_key: Option<CacheKey> = None;
    if in_center {
        rows.push(subagent_heading(view, &pane_ref.state, palette, cx));
    }

    let sagerun = view.sagerun_page.as_ref().zip(view.sagerun_vm.as_ref());
    let snapshot = view.snapshot.as_ref().filter(|_| sagerun.is_none());
    if view.loading && snapshot.is_none() && sagerun.is_none() {
        rows.push(
            div()
                .py(px(16.0))
                .child(crate::loading::render_list_skeleton(
                    SharedString::from(format!("subagent-load-sk-{slot_tag}")),
                    4,
                    *palette,
                    true,
                ))
                .into_any_element(),
        );
    } else if let Some(err) = view.error.as_deref() {
        rows.push(
            div()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(err.to_owned())
                .into_any_element(),
        );
    } else if let Some((page, vm)) = sagerun {
        let turns: Vec<_> = vm.turns.iter().zip(page.turns.as_slice()).rev().collect();
        let visible = view.sagerun_visible_turns.max(SAGERUN_PAGE_TURNS);
        let start = turns.len().saturating_sub(visible);
        let state = pane_ref.state.clone();
        let chat_id = view.child_thread_id.clone();
        let tab = match state.read(cx).right_pane_lens {
            crate::state::RightPaneLens::Subagent(id) if !in_center => Some(id),
            _ => None,
        };
        let load_earlier = move |cx: &mut App| {
            state.update(cx, |s, cx| s.load_earlier_sagerun_turns(&chat_id, tab, cx));
        };
        let shown = SubagentTurns {
            view,
            turns,
            start,
            chat_id: &view.child_thread_id,
            is_running: view.ui_state.is_running_pulse(),
            load_id: "subagent-sagerun-load-earlier",
        };
        shown.render(
            pane_ref,
            pane,
            palette,
            load_earlier,
            (&mut rows, &mut turn_rows),
            cx,
        );
    } else if let Some(snap) = snapshot {
        let key = snapshot_key(slot_tag, view, snap);
        let (projected, visible_chunks, scroll_handle, pending_anchor) =
            cached_projection(slot_tag, view, snap, cx);
        snapshot_scroll = Some(scroll_handle.clone());
        if let Some((prev_max, prev_off)) = pending_anchor {
            let restore_handle = scroll_handle.clone();
            window.on_next_frame(move |_, _| {
                let new_max = f32::from(restore_handle.max_offset().y).abs();
                let next_y = compute_scroll_offset_after_top_change(prev_max, new_max, prev_off);
                let cur = restore_handle.offset();
                restore_handle.set_offset(point(cur.x, px(next_y)));
            });
        }
        let turns: Vec<_> = projected
            .chunks
            .iter()
            .map(|(vm, turn)| (vm, turn))
            .collect();
        let start = turns.len().saturating_sub(visible_chunks.max(1));
        auto_load_key = (start > 0).then(|| key.clone());
        let pane_click = pane.clone();
        let shown = SubagentTurns {
            view,
            turns,
            start,
            chat_id: &view.parent_chat_id,
            is_running: false,
            load_id: "subagent-load-earlier",
        };
        let load_earlier = move |cx: &mut App| load_earlier_subagent_page(&key, &pane_click, cx);
        shown.render(
            pane_ref,
            pane,
            palette,
            load_earlier,
            (&mut rows, &mut turn_rows),
            cx,
        );
        if projected.skipped_items > 0 {
            rows.push(
                div()
                    .debug_selector(|| "subagent-skipped-items-notice".into())
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child(format!(
                        "{} more items could not be displayed.",
                        projected.skipped_items
                    ))
                    .into_any_element(),
            );
        }
        if snap.retention_limited {
            rows.push(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Earlier subagent turns were trimmed to stay within retention bounds.")
                    .into_any_element(),
            );
        }
    }

    if in_center {
        rows.push(subagent_actions(view, &pane_ref.state, palette).into_any_element());
    } else if let Some(button) = open_as_chat_button(view, &pane_ref.state, palette) {
        rows.push(h_flex().child(button).into_any_element());
    }
    let (scroll_handle, jump) = pane_ref.message_marks.update(cx, |marks, _| {
        let scroll = snapshot_scroll.unwrap_or_else(|| marks.scroll.clone());
        marks.set_rows(|turn_id| turn_rows.get(turn_id).copied(), scroll);
        (marks.scroll.clone(), marks.subagent_jump.clone())
    });
    if let Some(row) = jump.and_then(|turn_id| turn_rows.get(&turn_id)) {
        finish_subagent_jump(*row, &scroll_handle, pane, window);
    }

    let sh_scroll = scroll_handle.clone();
    let pane_scroll = pane.clone();
    let scroll = v_flex()
        .id("subagent-transcript-scroll")
        .debug_selector(|| "subagent-transcript-scroll".into())
        .size_full()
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
        .py(px(20.0))
        .gap(px(20.0))
        .children(rows.into_iter().map(centered_turn_slot));
    let marks = &pane_ref.message_marks;

    v_flex()
        .size_full()
        .when(!in_center, |wrap| {
            wrap.child(subagent_tab_header(view, &pane_ref.state, palette, cx))
        })
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(scroll)
                .child(MessageMarks::render_tracker(marks.clone()))
                .child(MessageMarks::render_over(marks, window)),
        )
        .when(in_center, |wrap| {
            wrap.child(read_only_footer(view, palette))
        })
        .into_any_element()
}

fn finish_subagent_jump(
    row: usize,
    scroll: &ScrollHandle,
    pane: &Entity<ChatPane>,
    window: &Window,
) {
    let (scroll, pane) = (scroll.clone(), pane.clone());
    window.on_next_frame(move |_, cx| {
        if let Some(row) = scroll.bounds_for_item(row) {
            let top = scroll.bounds().top() + SPACE_ABOVE_MESSAGE - row.top();
            let top = top.clamp(-scroll.max_offset().y, px(0.0));
            scroll.set_offset(point(scroll.offset().x, top));
        }
        pane.update(cx, |pane, cx| {
            pane.message_marks
                .update(cx, |marks, _| marks.subagent_jump = None);
            cx.notify();
        });
    });
}

struct SubagentTurns<'a> {
    view: &'a SubagentTranscriptView,
    turns: Vec<ShownTurn<'a>>,
    start: usize,
    chat_id: &'a str,
    is_running: bool,
    load_id: &'static str,
}

impl SubagentTurns<'_> {
    fn render(
        self,
        pane_ref: &ChatPane,
        pane: &Entity<ChatPane>,
        palette: &SagePalette,
        load_earlier: impl Fn(&mut App) + Clone + 'static,
        (rows, turn_rows): (&mut Vec<AnyElement>, &mut HashMap<String, usize>),
        cx: &mut App,
    ) {
        let (view, start, total) = (self.view, self.start, self.turns.len());
        let marks = &pane_ref.message_marks;
        let chat = (view.child_thread_id.as_str(), true);
        if let Some(new) = marks.read(cx).new_in(chat, &self.turns) {
            marks.update(cx, |marks, cx| marks.show(chat, new, cx));
        }
        let jump = marks.read(cx).subagent_jump.clone();
        let mut hidden = self.turns.iter().take(start);
        if hidden.any(|(_, turn)| Some(turn.id.as_str()) == jump.as_deref()) {
            cx.defer(load_earlier.clone());
        }
        if total == 0 {
            rows.push(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child("This subagent has no recorded turns yet.")
                    .into_any_element(),
            );
        }
        if start > 0 {
            let (load_id, hover) = (self.load_id, palette.row_hover);
            rows.push(
                h_flex()
                    .id(load_id)
                    .debug_selector(move || load_id.into())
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
                    .on_click(move |_, _, cx| load_earlier(cx))
                    .child(format!("Load earlier turns ({start} earlier)"))
                    .into_any_element(),
            );
        }
        let transcript_display = pane_ref.state.read(cx).transcript_display;
        let harness_brand = match view.identity.mark {
            HarnessMark::Brand(brand) => Some(brand),
            HarnessMark::Monogram { .. } => None,
        };
        let mut base_item_idx = 0usize;
        for (idx, (vm, proj)) in self.turns.into_iter().enumerate().skip(start) {
            let turn_sel = format!("sub-turn-row-{}", proj.id.as_str());
            let ctx = TurnRenderCtx {
                pane_ref,
                pane,
                palette,
                chat_id: Some(self.chat_id),
                harness_id: view.identity.harness_id.as_deref(),
                harness_brand,
                harness_display_name: Some(view.identity.harness_display_name.as_str()),
                author: None,
                chat_running: self.is_running,
                is_latest_turn: idx + 1 == total,
                read_only: true,
                access_is_read_only: true,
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
                html_thumbs: None,
                narrow_pane: false,
                annotation_marks: None,
            };
            turn_rows.insert(proj.id.as_str().to_owned(), rows.len());
            rows.push(
                div()
                    .id(SharedString::from(turn_sel.clone()))
                    .debug_selector(move || turn_sel)
                    .child(render_turn(vm, proj, &ctx, None))
                    .into_any_element(),
            );
            base_item_idx += proj.items.as_slice().len();
        }
    }
}
