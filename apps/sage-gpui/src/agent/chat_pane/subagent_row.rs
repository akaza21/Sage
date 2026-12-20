//! Inline clickable Subagent delegation row (`PR-16b` R1), overlapped group mark stack (R2),
//! and unified 9-state lifecycle chip.

#[path = "subagent_ctx.rs"]
mod subagent_ctx;
pub(super) use subagent_ctx::{SubagentRenderCtx, SubagentToolRowInput, render_subagent_tool_item};

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};
use sage_ui_model::{HarnessMark, SubagentIdentity, SubagentOrigin, SubagentUiState};

use crate::state::{SubagentTranscriptRequest, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};

/// Renders an overlapped stack of up to 3 distinct `HarnessMark`s plus `+k` for R2 group headers.
pub(super) fn render_mark_stack(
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
        distinct.push(HarnessMark::from_harness(None, "Agent", None));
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

/// Renders the unified 9-state / stalled status chip shared across R1 rows, R5 Overview,
/// and Sage-run transcript headers.
pub(crate) fn render_subagent_status_chip(
    id: impl Into<SharedString>,
    ui_state: SubagentUiState,
    state_reason: Option<&str>,
    stalled: bool,
    duration_tag: Option<&str>,
    palette: &SagePalette,
) -> AnyElement {
    let amber = hsla(0.11, 0.85, if palette.is_dark { 0.64 } else { 0.42 }, 1.0);
    let amber_bg = hsla(0.11, 0.85, if palette.is_dark { 0.50 } else { 0.46 }, 0.14);
    let (label, fg, bg, dot_color, struck) = if stalled && ui_state.is_active() {
        (
            "No output for 2m".to_owned(),
            amber,
            amber_bg,
            Some(amber),
            false,
        )
    } else {
        match ui_state {
            SubagentUiState::Queued | SubagentUiState::Starting | SubagentUiState::Running => (
                ui_state.label().to_owned(),
                palette.accent_text,
                palette.accent.opacity(0.14),
                Some(palette.accent),
                false,
            ),
            SubagentUiState::WaitingApproval
            | SubagentUiState::WaitingInput
            | SubagentUiState::WaitingSpawnApproval => (
                ui_state.label().to_owned(),
                amber,
                amber_bg,
                Some(amber),
                false,
            ),
            SubagentUiState::Completed => (
                duration_tag
                    .map(str::to_owned)
                    .unwrap_or_else(|| ui_state.label().to_owned()),
                palette.text_dim,
                palette.fill_soft,
                None,
                false,
            ),
            SubagentUiState::Failed => (
                ui_state.label().to_owned(),
                palette.danger,
                palette.danger.opacity(0.14),
                None,
                false,
            ),
            SubagentUiState::Cancelled | SubagentUiState::TimedOut | SubagentUiState::Unknown => (
                ui_state.label().to_owned(),
                palette.text_muted,
                palette.fill_soft,
                None,
                false,
            ),
            SubagentUiState::Orphaned => (
                ui_state.label().to_owned(),
                palette.text_dim,
                palette.fill_soft,
                None,
                true,
            ),
        }
    };
    let tip = state_reason
        .filter(|r| !r.trim().is_empty())
        .map(|r| format!("{label}: {r}"));
    h_flex()
        .id(id.into())
        .flex_shrink_0()
        .h(px(18.0))
        .px(px(6.0))
        .gap(px(4.0))
        .items_center()
        .rounded(px(5.0))
        .bg(bg)
        .when_some(tip, |el, t| {
            el.tooltip(move |w, cx| Tooltip::new(t.clone()).build(w, cx))
        })
        .when_some(dot_color, |el, c| {
            el.child(div().size(px(5.5)).rounded_full().flex_shrink_0().bg(c))
        })
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .when(struck, |d| d.line_through())
                .child(label),
        )
        .into_any_element()
}

pub(super) struct SubagentRowProps<'a> {
    pub id: String,
    pub parent_chat_id: Option<&'a str>,
    pub item_id: &'a str,
    pub child_thread_id: Option<&'a str>,
    pub role_label: &'a str,
    pub summary: &'a str,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<&'a str>,
    pub stalled: bool,
    pub duration_tag: Option<&'a str>,
}

/// Renders an inline clickable subagent delegation row (`PR-16b` R1):
/// `[mark 14px] role/title · model badge · 9-state chip · (Sage-run non-settled: cancel) · chevron`.
pub(super) fn render_subagent_row(
    props: &SubagentRowProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let clickable = props.parent_chat_id.is_some() && props.child_thread_id.is_some();
    let can_cancel =
        props.identity.origin == SubagentOrigin::SageRun && props.ui_state.is_active() && clickable;
    let st = state.clone();
    let pid = props.parent_chat_id.map(str::to_owned);
    let iid = props.item_id.to_owned();
    let cid = props.child_thread_id.map(str::to_owned);
    let role = props.role_label.to_owned();
    let open_identity = props.identity.clone();
    let open_state = props.ui_state;
    let open_reason = props.state_reason.map(str::to_owned);
    let open_stalled = props.stalled;
    let dbg_id = props.id.clone();
    let tooltip_text = props.identity.tooltip();
    let model_badge = props.identity.model_display_name.clone();

    let cancel_st = state.clone();
    let cancel_pid = props.parent_chat_id.map(str::to_owned);
    let cancel_cid = props.child_thread_id.map(str::to_owned);
    let cancel_id = SharedString::from(format!("{}-cancel", props.id));
    let chip_id = SharedString::from(format!("{}-chip", props.id));

    h_flex()
        .id(SharedString::from(props.id.clone()))
        .debug_selector(move || dbg_id.clone())
        .h(px(28.0))
        .px(px(6.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(7.0))
        .tooltip(move |w, cx| Tooltip::new(tooltip_text.clone()).build(w, cx))
        .when(clickable, |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    if let (Some(parent), Some(child)) = (pid.clone(), cid.clone()) {
                        st.update(cx, |s, cx| {
                            s.open_subagent(
                                SubagentTranscriptRequest {
                                    parent_chat_id: parent,
                                    item_id: iid.clone(),
                                    child_thread_id: child,
                                    role_label: role.clone(),
                                    identity: open_identity.clone(),
                                    ui_state: open_state,
                                    state_reason: open_reason.clone(),
                                    stalled: open_stalled,
                                },
                                cx,
                            );
                        });
                    }
                })
        })
        .child(harness_mark(&props.identity.mark, 14.0, palette))
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child(props.role_label.to_owned()),
        )
        .when_some(model_badge, |r, model| {
            r.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(160.0))
                    .truncate()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .child(model),
            )
        })
        .when(!props.summary.trim().is_empty(), |r| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(props.summary.to_owned()),
            )
        })
        .when(props.summary.trim().is_empty(), |r| r.child(div().flex_1()))
        .child(render_subagent_status_chip(
            chip_id,
            props.ui_state,
            props.state_reason,
            props.stalled,
            props.duration_tag,
            palette,
        ))
        .when(can_cancel, |r| {
            r.child(
                h_flex()
                    .id(cancel_id)
                    .h(px(19.0))
                    .px(px(5.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.danger)
                    .tooltip(|w, cx| Tooltip::new("Stop sub-agent").build(w, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if let (Some(parent), Some(child)) =
                            (cancel_pid.clone(), cancel_cid.clone())
                        {
                            cancel_st.update(cx, |s, cx| {
                                s.cancel_delegated_subthread(&parent, &child, cx);
                            });
                        }
                    })
                    .child("Stop"),
            )
        })
        .when(clickable, |r| {
            r.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_dim),
            )
        })
        .into_any_element()
}
