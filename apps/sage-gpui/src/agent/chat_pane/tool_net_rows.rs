//! Structured MCP, Web/Fetch, and generic Tool row renderers with expandable Input/Output drawers.

use gpui::{
    AnyElement, FontWeight, InteractiveElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::display_prefs::{ToolRowEnv, is_tool_live};
use super::format::{is_mcp_tool_label, strip_mcp_prefix};
use super::shimmer::render_shimmer_text;
use super::tool_detail::{attach_io_toggle, wrap_with_io_drawer};
use super::tool_rows::shimmer_glow;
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
    let clean_tool = strip_mcp_prefix(tool);
    let name = if server.trim().is_empty() || server.eq_ignore_ascii_case("MCP") {
        clean_tool.to_owned()
    } else {
        format!("{server}/{clean_tool}")
    };
    let live = is_tool_live(state);
    let failed = state == Some(ToolState::Failed);
    let effective_input = args
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| env.input_summary.map(str::trim).filter(|s| !s.is_empty()));
    let effective_result = result
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| env.output_summary.map(str::trim).filter(|s| !s.is_empty()));
    let expandable = effective_input.is_some() || effective_result.is_some();
    let tail = if live {
        progress
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(Some("running"))
    } else {
        match state {
            Some(ToolState::Completed) => Some("ok"),
            Some(ToolState::Failed) => Some("failed"),
            Some(ToolState::WaitingForApproval) => Some("approval"),
            Some(ToolState::Declined | ToolState::Cancelled) => Some("stopped"),
            _ => None,
        }
    };
    let inline_arg = effective_input
        .and_then(|s| s.lines().next())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let name_color = if live {
        palette.text_muted
    } else {
        palette.text_secondary
    };
    let row = h_flex()
        .id(SharedString::from(format!(
            "mcp-{}-{}",
            env.slot_tag, env.item_id
        )))
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .child(
            Icon::new(AssetIcon::Plug)
                .size(px(12.5))
                .text_color(if failed {
                    palette.danger.opacity(0.75)
                } else if live {
                    palette.accent
                } else if state == Some(ToolState::WaitingForApproval) {
                    palette.warning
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
                .text_color(name_color)
                .child(render_shimmer_text(
                    &name,
                    live,
                    shimmer_phase,
                    name_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(inline_arg, |r, a| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.0))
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
        .when(inline_arg.is_none(), |r| r.child(div().flex_1()))
        .when_some(tail, |r, t| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(if failed {
                        palette.danger.opacity(0.75)
                    } else if state == Some(ToolState::Completed) {
                        palette.success
                    } else if live {
                        palette.accent
                    } else if state == Some(ToolState::WaitingForApproval) {
                        palette.warning
                    } else {
                        palette.text_dim
                    })
                    .child(t.to_owned()),
            )
        });
    let row = attach_io_toggle(row, expandable, env);
    wrap_with_io_drawer(row, effective_input, effective_result, failed, env)
}

pub(super) fn render_web_row(
    label: &str,
    summary: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (state, shimmer_phase, palette) = (env.tool_state, env.shimmer_phase, env.palette);
    let live = is_tool_live(state);
    let failed = state == Some(ToolState::Failed);
    let effective_input = env
        .input_summary
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != label.trim());
    let effective_output = summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| env.output_summary.map(str::trim).filter(|s| !s.is_empty()));
    let expandable = effective_input.is_some() || effective_output.is_some();
    let base_color = if live {
        palette.text_muted
    } else {
        palette.text_secondary
    };
    let row = h_flex()
        .id(SharedString::from(format!(
            "web-{}-{}",
            env.slot_tag, env.item_id
        )))
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .child(
            Icon::new(AssetIcon::Globe)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger.opacity(0.75)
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
        .when(live, |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.accent)
                    .child("running"),
            )
        })
        .when(failed, |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.danger.opacity(0.75))
                    .child("failed"),
            )
        });
    let row = attach_io_toggle(row, expandable, env);
    wrap_with_io_drawer(row, effective_input, effective_output, failed, env)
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
    let is_mcp =
        is_mcp_tool_label(label) || raw_kind.is_some_and(|k| k.eq_ignore_ascii_case("mcp"));
    let badge = if is_mcp {
        "MCP"
    } else if raw_kind.is_some_and(|k| k.eq_ignore_ascii_case("extension")) {
        "Extension"
    } else {
        "Tool"
    };
    let raw_title = label.lines().next().unwrap_or(label).trim();
    let stripped = if is_mcp {
        strip_mcp_prefix(raw_title)
    } else {
        raw_title
    };
    let title = if stripped.is_empty() { badge } else { stripped };
    let effective_input = input_summary
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != title && *s != raw_title);
    let effective_output = output_summary.map(str::trim).filter(|s| !s.is_empty());
    let expandable = effective_input.is_some() || effective_output.is_some();
    let status_tail = match state {
        Some(ToolState::InProgress | ToolState::Pending) => Some("running"),
        Some(ToolState::Failed) => Some("failed"),
        Some(ToolState::WaitingForApproval) => Some("approval"),
        Some(ToolState::Declined | ToolState::Cancelled) => Some("stopped"),
        Some(ToolState::Completed) if is_mcp => Some("ok"),
        _ => None,
    };
    let title_color = if live {
        palette.text_muted
    } else if is_mcp {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let row = h_flex()
        .id(SharedString::from(format!(
            "oth-{}-{}",
            env.slot_tag, env.item_id
        )))
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .child(
            Icon::new(if is_mcp {
                AssetIcon::Plug
            } else {
                AssetIcon::Wrench
            })
            .size(px(12.0))
            .text_color(if failed {
                palette.danger.opacity(0.75)
            } else if live {
                palette.accent
            } else if state == Some(ToolState::WaitingForApproval) {
                palette.warning
            } else {
                palette.text_muted
            }),
        )
        .when(!is_mcp, |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_dim)
                    .child(badge),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(260.0))
                .truncate()
                .when(is_mcp, |d| {
                    d.font_family(MONO_FONT_FAMILY)
                        .font_weight(FontWeight::MEDIUM)
                })
                .text_size(px(if is_mcp { 11.5 } else { 12.0 }))
                .text_color(title_color)
                .child(render_shimmer_text(
                    title,
                    live,
                    shimmer_phase,
                    title_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(effective_input, |r, arg| {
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
        .when(effective_input.is_none(), |r| r.child(div().flex_1()))
        .when_some(status_tail, |r, tail| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(if failed {
                        palette.danger.opacity(0.75)
                    } else if state == Some(ToolState::Completed) {
                        palette.success
                    } else if live {
                        palette.accent
                    } else if state == Some(ToolState::WaitingForApproval) {
                        palette.warning
                    } else {
                        palette.text_dim
                    })
                    .child(tail),
            )
        });
    let row = attach_io_toggle(row, expandable, env);
    wrap_with_io_drawer(row, effective_input, effective_output, failed, env)
}
