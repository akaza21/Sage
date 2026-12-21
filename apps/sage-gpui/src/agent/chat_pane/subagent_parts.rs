//! Compact reusable subagent UI helpers (R2 overlapped mark stack, F1 spawn approval card,
//! and R3 Sage-run header bar) shared by `subagent_row.rs` and `subagent_view.rs`.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use sage_ui_model::HarnessMark;

use super::render_subagent_status_chip;
use crate::state::{SubagentTranscriptView, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};

/// Renders an overlapped stack of up to 3 distinct `HarnessMark`s plus `+k` for R2 group headers.
pub(in super::super) fn render_mark_stack(
    marks: &[HarnessMark],
    size_px: f32,
    palette: &SagePalette,
) -> AnyElement {
    let mut distinct: Vec<HarnessMark> = Vec::new();
    for &mark in marks {
        if !distinct.contains(&mark) {
            distinct.push(mark);
        }
    }
    if distinct.is_empty() {
        distinct.push(HarnessMark::from_harness(None, "Sub-agent", None));
    }
    let overflow = distinct.len().saturating_sub(3);
    let mut row = h_flex().items_center().flex_shrink_0();
    for (idx, mark) in distinct.into_iter().take(3).enumerate() {
        let tile = div()
            .flex_shrink_0()
            .when(idx > 0, |d| d.ml(px(-4.0)))
            .rounded(px((size_px * 0.35).max(3.0)))
            .bg(palette.card)
            .child(harness_mark(&mark, size_px, palette));
        row = row.child(tile);
    }
    if overflow > 0 {
        row = row.child(
            div()
                .ml(px(3.0))
                .px(px(4.0))
                .h(px(15.0))
                .rounded(px(4.0))
                .bg(palette.fill_soft)
                .flex()
                .items_center()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(format!("+{overflow}")),
        );
    }
    row.into_any_element()
}

fn spawn_action_btn(
    id: String,
    label: &'static str,
    fg: Hsla,
    bg: Hsla,
    hover: Hsla,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    h_flex()
        .id(SharedString::from(id))
        .h(px(21.0))
        .px(px(7.0))
        .rounded(px(5.0))
        .bg(bg)
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx);
        })
        .child(label)
        .into_any_element()
}

/// F1: wraps an inline subagent row with the first-spawn / shared-write approval bar.
pub(super) fn wrap_spawn_approval_card(
    row: AnyElement,
    id_prefix: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
    is_shared_write: bool,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let (p1, c1, st1) = (
        parent_chat_id.to_owned(),
        child_chat_id.to_owned(),
        state.clone(),
    );
    let (p2, c2, st2) = (
        parent_chat_id.to_owned(),
        child_chat_id.to_owned(),
        state.clone(),
    );
    let (p3, c3, st3) = (
        parent_chat_id.to_owned(),
        child_chat_id.to_owned(),
        state.clone(),
    );
    let prompt = if is_shared_write {
        "Allow this sub-agent to edit files in the shared workspace?"
    } else {
        "Allow this chat to start a sub-agent?"
    };
    let dbg_card = format!("f1-spawn-card-{child_chat_id}");
    v_flex()
        .debug_selector(move || dbg_card.clone())
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.hairline)
        .bg(palette.subcard)
        .child(row)
        .child(
            h_flex()
                .px(px(8.0))
                .pb(px(7.0))
                .gap(px(6.0))
                .items_center()
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child(prompt),
                )
                .child(spawn_action_btn(
                    format!("{id_prefix}-allow-once"),
                    "Allow",
                    palette.accent_text,
                    palette.accent.opacity(0.16),
                    hover,
                    move |cx| {
                        st1.update(cx, |s, cx| s.approve_delegated_spawn(&p1, &c1, false, cx))
                    },
                ))
                .when(!is_shared_write, |bar| {
                    bar.child(spawn_action_btn(
                        format!("{id_prefix}-allow-chat"),
                        "Allow for this chat",
                        palette.accent_text,
                        palette.accent.opacity(0.16),
                        hover,
                        move |cx| {
                            st2.update(cx, |s, cx| s.approve_delegated_spawn(&p2, &c2, true, cx));
                        },
                    ))
                })
                .child(spawn_action_btn(
                    format!("{id_prefix}-decline"),
                    "Decline",
                    palette.danger,
                    palette.fill_soft,
                    hover,
                    move |cx| st3.update(cx, |s, cx| s.decline_delegated_spawn(&p3, &c3, cx)),
                )),
        )
        .into_any_element()
}

/// R3: header bar for a Sage-run subagent transcript tab with "Open as chat" action.
pub(in super::super) fn render_sagerun_header_bar(
    view: &SubagentTranscriptView,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let tip = view.identity.tooltip_for_state(view.ui_state);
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
