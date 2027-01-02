//! The row of a command, with its output below it.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::collapse_windows_path_backslashes;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;

use super::display_prefs::shell_error_line;
use super::format::opt_str;
use super::tool_detail::{ToolRow, filled, render_tool_io_drawer};
use super::tool_families::{is_mcp_tool_label, strip_leading_shell_prompt, strip_mcp_prefix};
use super::tool_wording::tool_state_word;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, ui_px};

const LONG_COMMAND_CHARS: usize = 56;

fn written(text: Option<&str>) -> Option<&str> {
    text.map(str::trim_end).filter(|text| !text.is_empty())
}

pub(super) fn render_shell_row(presentation: &ToolPresentation, row: &ToolRow<'_>) -> AnyElement {
    let ToolPresentation::Execute {
        label,
        display_command,
        exit_code,
        output_head,
        output_tail,
        output_omitted_lines,
        ..
    } = presentation
    else {
        return div().into_any_element();
    };
    let (palette, exit_code) = (row.palette, *exit_code);
    let (label, command) = (label.as_str().trim(), filled(opt_str(display_command)));
    let (command, input) = if is_mcp_tool_label(label) {
        (command.unwrap_or(label), filled(row.input))
    } else {
        let command = command.or(filled(row.input)).unwrap_or(label);
        (strip_leading_shell_prompt(command), None)
    };
    let command = collapse_windows_path_backslashes(command);
    let is_mcp = is_mcp_tool_label(&command);
    let (icon, unnamed, strip) = if is_mcp {
        (
            AssetIcon::Plug,
            "MCP tool",
            strip_mcp_prefix as fn(&str) -> &str,
        )
    } else {
        let strip = strip_leading_shell_prompt as fn(&str) -> &str;
        (AssetIcon::Terminal, "(command)", strip)
    };
    let full = strip(&command);
    let mut lines = command.lines().filter_map(|line| filled(Some(line)));
    let first = lines.next().map_or(unnamed, strip);
    let has_more_lines = lines.next().is_some();

    let input = input.map(collapse_windows_path_backslashes);
    let input = input.as_deref().filter(|input| {
        let named = [command.as_ref(), full];
        !named.iter().any(|name| input.eq_ignore_ascii_case(name))
    });
    let output = match (written(opt_str(output_head)), written(opt_str(output_tail))) {
        (Some(head), Some(tail)) => {
            let hidden = output_omitted_lines.filter(|&lines| lines > 0);
            let hidden = hidden.map(|lines| format!("\n… {lines} lines hidden"));
            format!("{head}{}\n{tail}", hidden.unwrap_or_default())
        }
        (output, None) | (None, output) => {
            let output = output.or(written(row.output));
            output.unwrap_or_default().to_owned()
        }
    };
    let output = Some(output.as_str()).filter(|output| !output.is_empty());

    let has_io = input.is_some() || output.is_some();
    let can_open = has_io || has_more_lines || full.chars().count() > LONG_COMMAND_CHARS;
    let is_open = can_open && row.is_open;
    let failed = exit_code.is_some_and(|code| code != 0) || row.has_failed();
    let done = palette.success;
    let (icon_color, status_color, status) = match exit_code {
        Some(code) => {
            let color = if code == 0 {
                done
            } else {
                palette.danger.opacity(0.75)
            };
            (color, color, Some(format!("exit {code}")))
        }
        None => {
            let word = match row.item.tool_state {
                Some(ToolState::WaitingForApproval) => Some("Waiting for approval"),
                state => tool_state_word(state),
            };
            let icon_color = row.state_color(done, palette.text_muted);
            (icon_color, row.quiet_color(done), word.map(str::to_owned))
        }
    };
    let text_color = if is_mcp && !row.is_live() {
        palette.text_primary
    } else {
        row.text_color()
    };
    let shown = if is_open && !full.is_empty() {
        full.to_owned()
    } else if has_more_lines {
        format!("{first} …")
    } else {
        first.to_owned()
    };
    let argument = input.filter(|_| is_mcp);
    let argument = argument.and_then(|input| filled(input.lines().next()));
    let text = row
        .moving_text(&shown, text_color)
        .min_w_0()
        .font_family(MONO_FONT_FAMILY)
        .text_size(ui_px(12.0));
    let text = if is_open {
        text.flex_1().whitespace_normal().line_height(ui_px(17.5))
    } else if argument.is_some() {
        text.flex_shrink_0().truncate()
    } else {
        text.flex_1().truncate()
    };
    let icon = Icon::new(icon).size(px(12.5)).text_color(icon_color);
    let header = h_flex()
        .id(SharedString::from(row.id("sh")))
        .w_full()
        .min_w_0()
        .px(px(6.0))
        .gap(px(7.0))
        .rounded(px(6.0))
        .map(|header| {
            if is_open {
                header.min_h(px(26.0)).py(px(4.0)).items_start()
            } else {
                header.h(px(26.0))
            }
        })
        .when(can_open, |header| row.opens_io(header))
        .child(
            div()
                .flex_shrink_0()
                .when(is_open, |icon| icon.pt(px(2.0)))
                .child(icon),
        )
        .child(text)
        .children(argument.map(|argument| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(ui_px(11.0))
                .text_color(palette.text_muted)
                .child(argument.to_owned())
        }))
        .children(status.map(|status| {
            div()
                .flex_shrink_0()
                .text_size(ui_px(11.0))
                .text_color(status_color)
                .child(status)
        }))
        .children(can_open.then(|| row.chevron()));
    let error = output.filter(|_| failed && !row.is_open);
    let error = error.and_then(shell_error_line).map(|line| {
        let selector = format!("shell-error-line-{}", row.item.id.as_str());
        div()
            .debug_selector(|| selector)
            .pl(px(25.5))
            .pr(px(6.0))
            .truncate()
            .font_family(MONO_FONT_FAMILY)
            .text_size(ui_px(11.5))
            .text_color(palette.danger.opacity(0.85))
            .child(line.to_owned())
    });
    let drawer =
        (has_io && row.is_open).then(|| render_tool_io_drawer(input, output, failed, palette));
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(3.0))
        .child(header)
        .children(error)
        .children(drawer)
        .into_any_element()
}
