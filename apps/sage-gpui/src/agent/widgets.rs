//! Shared Agent Mode transcript/status mini-widgets (`render_plan_card`,
//! `render_tool_row`, `render_failure_banner`).

use gpui::{FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{PlanEntry, PlanEntryState, ToolPresentation};

use crate::theme::SagePalette;

pub(crate) fn render_plan_card(entries: &[PlanEntry], palette: &SagePalette) -> impl IntoElement {
    let mut card = v_flex()
        .p(px(10.0))
        .gap(px(5.0))
        .rounded(px(8.0))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child("Plan"),
        );
    for e in entries {
        let (icon, color) = match e.state {
            PlanEntryState::Completed => (IconName::CircleCheck, palette.success),
            PlanEntryState::InProgress => (IconName::LoaderCircle, palette.accent),
            PlanEntryState::Failed => (IconName::CircleX, palette.danger),
            PlanEntryState::Pending | PlanEntryState::Skipped => {
                (IconName::Square, palette.text_muted)
            }
        };
        card = card.child(
            h_flex()
                .gap(px(6.0))
                .child(Icon::new(icon).size(px(12.0)).text_color(color))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(e.label.as_str().to_owned()),
                ),
        );
    }
    card
}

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
    let (badge, color) = match state {
        Some(ToolState::Completed) => ("done", palette.success),
        Some(ToolState::Failed) => ("failed", palette.danger),
        Some(ToolState::InProgress | ToolState::Pending) => ("running", palette.accent),
        Some(ToolState::WaitingForApproval) => ("approval", palette.warning),
        Some(ToolState::Declined | ToolState::Cancelled) => ("stopped", palette.text_muted),
        None => ("", palette.text_muted),
    };
    h_flex()
        .px(px(10.0))
        .py(px(4.0))
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent_text)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label.to_owned()),
        )
        .when(!badge.is_empty(), |d| {
            d.child(div().text_size(px(10.0)).text_color(color).child(badge))
        })
}

pub(crate) fn render_failure_banner(
    message: &str,
    hint: Option<&str>,
    palette: &SagePalette,
) -> impl IntoElement {
    v_flex()
        .p(px(10.0))
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(palette.danger_surface)
        .border_1()
        .border_color(palette.danger)
        .child(
            h_flex()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(14.0))
                        .text_color(palette.danger),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.danger)
                        .child(message.to_owned()),
                ),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(h.to_owned()),
            )
        })
}
