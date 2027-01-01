//! Structured MCP, Web/Fetch, and generic Tool row renderers with expandable Input/Output drawers.

use gpui::{AnyElement, FontWeight, ParentElement, Styled, div, prelude::*, px};
use gpui_component::Icon;
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::tool_detail::{ToolRow, filled};
use super::tool_families::{is_mcp_tool_label, strip_mcp_prefix};
use super::tool_rows::render_tail;
use super::tool_wording::tool_state_word;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, ui_px};

pub(super) fn render_mcp_row(
    server: &str,
    tool: &str,
    progress: Option<&str>,
    row: &ToolRow<'_>,
) -> AnyElement {
    let clean_tool = strip_mcp_prefix(tool);
    let name = if server.trim().is_empty() || server.eq_ignore_ascii_case("MCP") {
        clean_tool.to_owned()
    } else {
        format!("{server}/{clean_tool}")
    };
    let input = filled(row.input);
    let tail = if row.is_live() {
        filled(progress)
    } else {
        tool_state_word(row.item.tool_state)
            .or((row.item.tool_state == Some(ToolState::Completed)).then_some("ok"))
    };
    let argument = input.and_then(|input| filled(input.lines().next()));
    let muted = row.palette.text_muted;
    let icon = Icon::new(AssetIcon::Plug)
        .size(px(12.5))
        .text_color(row.state_color(muted, muted));
    let line = row
        .line("mcp", icon)
        .child(
            row.moving_text(&name, row.text_color())
                .flex_shrink_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(ui_px(11.5))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            row.moving_text(argument.unwrap_or_default(), muted)
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(ui_px(11.0)),
        )
        .children(tail.map(|tail| render_tail(tail, row)));
    row.with_io(line, input)
}

pub(super) fn render_web_row(label: &str, row: &ToolRow<'_>) -> AnyElement {
    let input = filled(row.input).filter(|input| *input != label.trim());
    let icon = Icon::new(AssetIcon::Globe)
        .size(px(12.0))
        .text_color(row.quiet_color(row.palette.text_muted));
    let line = row
        .line("web", icon)
        .child(
            row.moving_text(label, row.text_color())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_px(11.5)),
        )
        .children(tool_state_word(row.item.tool_state).map(|word| render_tail(word, row)));
    row.with_io(line, input)
}

pub(super) fn render_other_row(
    label: &str,
    raw_kind: Option<&str>,
    row: &ToolRow<'_>,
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
    let input = filled(row.input).filter(|input| *input != title && *input != raw_title);
    let tail = tool_state_word(row.item.tool_state)
        .or((is_mcp && row.item.tool_state == Some(ToolState::Completed)).then_some("ok"));
    let title_color = if is_mcp && !row.is_live() {
        row.palette.text_primary
    } else {
        row.text_color()
    };
    let muted = row.palette.text_muted;
    let icon = Icon::new(icon)
        .size(px(12.0))
        .text_color(row.state_color(muted, muted));
    let line = row
        .line("oth", icon)
        .when(!is_mcp, |line| {
            line.child(
                div()
                    .flex_shrink_0()
                    .text_size(ui_px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(row.palette.text_dim)
                    .child(badge),
            )
        })
        .child(
            row.moving_text(title, title_color)
                .flex_shrink_0()
                .max_w(px(260.0))
                .truncate()
                .text_size(ui_px(12.0))
                .when(is_mcp, |title| {
                    title
                        .font_family(MONO_FONT_FAMILY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(ui_px(11.5))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(ui_px(11.0))
                .text_color(row.palette.text_muted)
                .children(
                    input.map(|input| input.lines().next().unwrap_or(input).trim().to_owned()),
                ),
        )
        .children(tail.map(|tail| render_tail(tail, row)));
    row.with_io(line, input)
}
