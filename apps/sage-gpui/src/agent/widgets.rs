//! Shared Agent Mode transcript widgets: inline Plan Artifact Card, flat tool rows
//! (with muted non-alarming tool errors), and terminal failure banners.

use gpui::{
    Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{PlanEntry, PlanEntryState, ToolPresentation};

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

pub(crate) struct PlanCardProps<'a> {
    pub entries: &'a [PlanEntry],
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub chat_id: Option<&'a str>,
    pub can_proceed: bool,
}

/// Renders an inline Plan Artifact Card (`#131317`, `8px` radius, kind badge, `Open` + blue `Proceed`).
pub(crate) fn render_plan_card(
    props: &PlanCardProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let PlanCardProps {
        entries,
        slot_tag,
        item_id,
        chat_id,
        can_proceed,
    } = *props;
    let total = entries.len();
    let done = entries
        .iter()
        .filter(|e| e.state == PlanEntryState::Completed)
        .count();
    let open_st = state.clone();
    let proceed_st = state.clone();
    let proceed_cid = chat_id.map(str::to_owned);
    let show_proceed = can_proceed && done < total && chat_id.is_some();

    let mut card = v_flex()
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(38.0))
                .px(px(12.0))
                .gap(px(8.0))
                .items_center()
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(14.0))
                        .text_color(palette.accent_text),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Plan"),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(5.0))
                        .bg(palette.fill_soft)
                        .text_size(px(10.5))
                        .text_color(palette.text_muted)
                        .child(format!("{done}/{total} steps")),
                )
                .child(div().flex_1())
                .child(
                    Button::new(SharedString::from(format!(
                        "plan-open-{slot_tag}-{item_id}"
                    )))
                    .label("Open")
                    .ghost()
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        open_st.update(cx, |s, cx| {
                            s.right_pane_lens = RightPaneLens::Artifacts;
                            s.set_right_pane(true, s.right_pane_expanded, cx);
                            cx.notify();
                        });
                    }),
                )
                .when(show_proceed, |bar| {
                    bar.child(
                        div()
                            .id(SharedString::from(format!("plan-go-{slot_tag}-{item_id}")))
                            .h(px(24.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(palette.accent)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_inverse)
                            .on_click(move |_, _, cx| {
                                if let Some(cid) = proceed_cid.clone() {
                                    proceed_st.update(cx, |s, cx| {
                                        let _ = s.dispatch_prompt_to_chat(
                                            Some(cid),
                                            "Proceed with this plan.".to_owned(),
                                            false,
                                            cx,
                                        );
                                    });
                                }
                            })
                            .child("Proceed"),
                    )
                }),
        );

    let mut steps = v_flex().px(px(12.0)).py(px(8.0)).gap(px(5.0));
    for e in entries {
        let (icon, color) = match e.state {
            PlanEntryState::Completed => (IconName::CircleCheck, palette.success),
            PlanEntryState::InProgress => (IconName::LoaderCircle, palette.accent),
            PlanEntryState::Failed => (IconName::CircleX, palette.text_muted),
            PlanEntryState::Pending | PlanEntryState::Skipped => {
                (IconName::Square, palette.text_muted)
            }
        };
        steps = steps.child(
            h_flex()
                .gap(px(7.0))
                .items_center()
                .child(Icon::new(icon).size(px(12.0)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(palette.text_secondary)
                        .child(e.label.as_str().to_owned()),
                ),
        );
    }
    card = card.child(steps);
    card
}

/// Renders a quiet flat tool call row with a 6px status dot and muted grey error styling.
pub(crate) fn render_tool_row(
    p: &ToolPresentation,
    state: Option<ToolState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let (kind, label) = match p {
        ToolPresentation::Read { label, .. } => ("Read", label.as_str()),
        ToolPresentation::Edit { label, .. } => ("Edit", label.as_str()),
        ToolPresentation::Delete { label, .. } => ("Delete", label.as_str()),
        ToolPresentation::Move { label, .. } => ("Move", label.as_str()),
        ToolPresentation::Search { label, .. } => ("Search", label.as_str()),
        ToolPresentation::Execute { label, .. } => ("Run", label.as_str()),
        ToolPresentation::Fetch { label, .. } => ("Fetch", label.as_str()),
        ToolPresentation::WebSearch { label } => ("Web", label.as_str()),
        ToolPresentation::ImageView { label, .. } => ("Image", label.as_str()),
        ToolPresentation::Think { label, .. } => ("Think", label.as_str()),
        ToolPresentation::SwitchMode { label, .. } => ("Mode", label.as_str()),
        ToolPresentation::Mcp { label, .. } => ("MCP", label.as_str()),
        ToolPresentation::Subagent { label, .. } => ("Agent", label.as_str()),
        ToolPresentation::Other { label, .. } => ("Tool", label.as_str()),
    };
    let (dot_color, badge) = match state {
        Some(ToolState::Completed) => (palette.success, ""),
        Some(ToolState::Failed) => (palette.text_muted, "failed"),
        Some(ToolState::InProgress | ToolState::Pending) => (palette.accent, "running"),
        Some(ToolState::WaitingForApproval) => (palette.warning, "approval"),
        Some(ToolState::Declined | ToolState::Cancelled) => (palette.text_dim, "stopped"),
        None => (palette.text_dim, ""),
    };
    let one_line = label.lines().next().unwrap_or(label).trim().to_owned();
    h_flex()
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .size(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(dot_color),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(palette.text_secondary)
                .child(one_line),
        )
        .when(!badge.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(badge),
            )
        })
}

pub(crate) fn render_failure_banner(
    message: &str,
    hint: Option<&str>,
    palette: &SagePalette,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .p(px(12.0))
        .gap(px(4.0))
        .rounded(px(10.0))
        .bg(palette.danger_surface)
        .border_1()
        .border_color(palette.danger)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(8.0))
                .child(
                    div().pt(px(2.0)).flex_shrink_0().child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(14.0))
                            .text_color(palette.danger),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.danger)
                        .child(message.to_owned()),
                ),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(h.to_owned()),
            )
        })
}
