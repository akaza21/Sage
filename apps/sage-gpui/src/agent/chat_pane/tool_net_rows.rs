//! Structured MCP, Web/Fetch, and generic Tool row renderers with expandable Input/Output drawers.

use gpui::{AnyElement, FontWeight, ParentElement, Styled, div, prelude::*, px};
use gpui_component::Icon;
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::display_prefs::ToolRowEnv;
use super::format::{is_mcp_tool_label, strip_mcp_prefix};
use super::tool_detail::{filled, tool_row_shell, wrap_with_io_drawer};
use super::tool_rows::render_tail;
use super::tool_wording::tool_state_word;
use crate::theme::MONO_FONT_FAMILY;

pub(super) fn render_mcp_row(
    server: &str,
    tool: &str,
    progress: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let clean_tool = strip_mcp_prefix(tool);
    let name = if server.trim().is_empty() || server.eq_ignore_ascii_case("MCP") {
        clean_tool.to_owned()
    } else {
        format!("{server}/{clean_tool}")
    };
    let input = filled(env.input_summary);
    let tail = if env.is_live() {
        filled(progress)
    } else {
        tool_state_word(env.tool_state)
            .or((env.tool_state == Some(ToolState::Completed)).then_some("ok"))
    };
    let argument = input.and_then(|input| filled(input.lines().next()));
    let muted = env.palette.text_muted;
    let icon = Icon::new(AssetIcon::Plug)
        .size(px(12.5))
        .text_color(env.state_color(muted, muted));
    let id = format!("mcp-{}-{}", env.slot_tag, env.item_id);
    let row = tool_row_shell(id.into(), icon)
        .child(
            env.moving_text(&name, env.text_color())
                .flex_shrink_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            env.moving_text(argument.unwrap_or_default(), muted)
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.0)),
        )
        .children(tail.map(|tail| render_tail(tail, env)));
    wrap_with_io_drawer(row, input, filled(env.output_summary), env)
}

pub(super) fn render_web_row(label: &str, env: &ToolRowEnv<'_>) -> AnyElement {
    let input = filled(env.input_summary).filter(|input| *input != label.trim());
    let icon = Icon::new(AssetIcon::Globe)
        .size(px(12.0))
        .text_color(env.quiet_color(env.palette.text_muted));
    let id = format!("web-{}-{}", env.slot_tag, env.item_id);
    let row = tool_row_shell(id.into(), icon)
        .child(
            env.moving_text(label, env.text_color())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5)),
        )
        .children(tool_state_word(env.tool_state).map(|word| render_tail(word, env)));
    wrap_with_io_drawer(row, input, filled(env.output_summary), env)
}

pub(super) fn render_other_row(
    label: &str,
    raw_kind: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let is_kind = |kind: &str| raw_kind.is_some_and(|raw| raw.eq_ignore_ascii_case(kind));
    let is_mcp = is_mcp_tool_label(label) || is_kind("mcp");
    let (icon, badge) = if is_mcp {
        (AssetIcon::Plug, "MCP")
    } else if is_kind("extension") {
        (AssetIcon::Wrench, "Extension")
    } else {
        (AssetIcon::Wrench, "Tool")
    };
    let raw_title = label.lines().next().unwrap_or(label).trim();
    let title = if is_mcp {
        strip_mcp_prefix(raw_title)
    } else {
        raw_title
    };
    let title = if title.is_empty() { badge } else { title };
    let input = filled(env.input_summary).filter(|input| *input != title && *input != raw_title);
    let tail = tool_state_word(env.tool_state)
        .or((is_mcp && env.tool_state == Some(ToolState::Completed)).then_some("ok"));
    let title_color = if is_mcp && !env.is_live() {
        env.palette.text_primary
    } else {
        env.text_color()
    };
    let muted = env.palette.text_muted;
    let icon = Icon::new(icon)
        .size(px(12.0))
        .text_color(env.state_color(muted, muted));
    let id = format!("oth-{}-{}", env.slot_tag, env.item_id);
    let row = tool_row_shell(id.into(), icon)
        .when(!is_mcp, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(env.palette.text_dim)
                    .child(badge),
            )
        })
        .child(
            env.moving_text(title, title_color)
                .flex_shrink_0()
                .max_w(px(260.0))
                .truncate()
                .text_size(px(12.0))
                .when(is_mcp, |title| {
                    title
                        .font_family(MONO_FONT_FAMILY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(11.5))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.0))
                .text_color(env.palette.text_muted)
                .children(
                    input.map(|input| input.lines().next().unwrap_or(input).trim().to_owned()),
                ),
        )
        .children(tail.map(|tail| render_tail(tail, env)));
    wrap_with_io_drawer(row, input, filled(env.output_summary), env)
}
