//! Shared Agent Mode transcript widgets: flat tool rows (with muted non-alarming
//! tool errors) and terminal failure banners.

use gpui::{FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;

use crate::theme::SagePalette;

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
