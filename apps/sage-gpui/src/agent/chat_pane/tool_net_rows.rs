//! Structured MCP and Web/Fetch tool row renderers with live shimmer and failure output.

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::shimmer::render_shimmer_text;
use super::tool_extra::render_tool_output_summary;
use super::tool_rows::{ToolRowEnv, is_tool_live, shimmer_glow};
use crate::theme::MONO_FONT_FAMILY;

pub(super) fn render_mcp_row(
    server: &str,
    tool: &str,
    args: Option<&str>,
    result: Option<&str>,
    progress: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (state, shimmer_phase, palette) = (env.tool_state, env.shimmer_phase, env.palette);
    let name = if server.trim().is_empty()
        || (server.eq_ignore_ascii_case("MCP") && (tool.contains(": ") || tool.contains('/')))
    {
        tool.to_owned()
    } else {
        format!("{server}/{tool}")
    };
    let live = is_tool_live(state);
    let failed = state == Some(ToolState::Failed);
    let effective_result = result
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env.output_summary.filter(|s| !s.trim().is_empty()));
    let tail = if live {
        progress
            .filter(|s| !s.trim().is_empty())
            .or(Some("running"))
    } else {
        effective_result.or(match state {
            Some(ToolState::Completed) => Some("ok"),
            Some(ToolState::Failed) => Some("failed"),
            _ => None,
        })
    };
    let row = h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::Wrench)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger
                } else if live {
                    palette.accent
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if live {
                    palette.text_muted
                } else {
                    palette.text_primary
                })
                .child(render_shimmer_text(
                    &name,
                    live,
                    shimmer_phase,
                    if live {
                        palette.text_muted
                    } else {
                        palette.text_primary
                    },
                    shimmer_glow(palette),
                )),
        )
        .when_some(args.filter(|s| !s.trim().is_empty()), |r, a| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .child(render_shimmer_text(
                        a,
                        live,
                        shimmer_phase,
                        palette.text_muted,
                        shimmer_glow(palette),
                    )),
            )
        })
        .when(args.is_none_or(|s| s.trim().is_empty()), |r| {
            r.child(div().flex_1())
        })
        .when_some(tail, |r, t| {
            r.child(
                div()
                    .max_w(px(160.0))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(if failed {
                        palette.danger
                    } else if state == Some(ToolState::Completed) {
                        palette.success
                    } else if live {
                        palette.accent
                    } else {
                        palette.text_dim
                    })
                    .child(t.to_owned()),
            )
        });
    if failed && let Some(sum) = effective_result {
        return v_flex()
            .gap(px(3.0))
            .child(row)
            .child(render_tool_output_summary(sum, true, palette))
            .into_any_element();
    }
    row.into_any_element()
}

pub(super) fn render_web_row(
    label: &str,
    summary: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (state, shimmer_phase, palette) = (env.tool_state, env.shimmer_phase, env.palette);
    let live = is_tool_live(state);
    let failed = state == Some(ToolState::Failed);
    let base_color = if failed {
        palette.danger
    } else if live {
        palette.text_muted
    } else {
        palette.text_body
    };
    let row = h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::Globe)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger
                } else if live {
                    palette.accent
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .text_color(base_color)
                .child(render_shimmer_text(
                    label,
                    live,
                    shimmer_phase,
                    base_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(summary.filter(|s| !s.trim().is_empty()), |r, s| {
            r.child(
                div()
                    .max_w(px(150.0))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(s.to_owned()),
            )
        })
        .when(live, |r| {
            r.child(
                div()
                    .text_size(px(10.5))
                    .text_color(palette.accent)
                    .child("running"),
            )
        });
    let err_sum = failed
        .then_some(
            summary
                .filter(|s| !s.trim().is_empty())
                .or_else(|| env.output_summary.filter(|s| !s.trim().is_empty())),
        )
        .flatten();
    if let Some(sum) = err_sum {
        return v_flex()
            .gap(px(3.0))
            .child(row)
            .child(render_tool_output_summary(sum, true, palette))
            .into_any_element();
    }
    row.into_any_element()
}

pub(super) fn render_other_row(
    label: &str,
    raw_kind: Option<&str>,
    input_summary: Option<&str>,
    output_summary: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (state, shimmer_phase, palette) = (env.tool_state, env.shimmer_phase, env.palette);
    let live = is_tool_live(state);
    let failed = state == Some(ToolState::Failed);
    let badge = if raw_kind.is_some_and(|k| k.eq_ignore_ascii_case("extension")) {
        "Extension"
    } else {
        "Tool"
    };
    let title = label.lines().next().unwrap_or(label).trim();
    let title = if title.is_empty() { badge } else { title };
    let inline_input = input_summary
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != title);
    let status_tail = match state {
        Some(ToolState::InProgress | ToolState::Pending) => Some("running"),
        Some(ToolState::Failed) => Some("failed"),
        Some(ToolState::WaitingForApproval) => Some("approval"),
        Some(ToolState::Declined | ToolState::Cancelled) => Some("stopped"),
        _ => None,
    };
    let title_color = if failed {
        palette.danger
    } else if live {
        palette.text_muted
    } else {
        palette.text_secondary
    };
    let row = h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::Wrench)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger
                } else if live {
                    palette.accent
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_dim)
                .child(badge),
        )
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(260.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(title_color)
                .child(render_shimmer_text(
                    title,
                    live,
                    shimmer_phase,
                    title_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(inline_input, |r, arg| {
            let line = arg.lines().next().unwrap_or(arg).trim().to_owned();
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(line),
            )
        })
        .when(inline_input.is_none(), |r| r.child(div().flex_1()))
        .when_some(status_tail, |r, tail| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(if failed {
                        palette.danger
                    } else if live {
                        palette.accent
                    } else {
                        palette.text_dim
                    })
                    .child(tail),
            )
        });
    if let Some(sum) = output_summary.filter(|s| !s.trim().is_empty())
        && (failed || inline_input.is_none())
    {
        return v_flex()
            .gap(px(3.0))
            .child(row)
            .child(render_tool_output_summary(sum, failed, palette))
            .into_any_element();
    }
    row.into_any_element()
}
