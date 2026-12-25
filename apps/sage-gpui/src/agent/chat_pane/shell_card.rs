//! Collapsible Shell command card with live left-to-right shimmer and bounded output preview.

use gpui::{
    AnyElement, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::display_prefs::{ToolRowEnv, shell_error_line};
use super::format::{
    format_shell_header_line, is_mcp_tool_label, strip_leading_shell_prompt, strip_mcp_prefix,
};
use super::tool_detail::{filled, render_tool_io_drawer, toggles_io};
use super::tool_wording::tool_state_word;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::fold_icon;

const MAX_SHELL_OUTPUT_CHARS: usize = 1200;

/// What a shell tool ran and what came back, next to what every tool row knows.
pub(super) struct ShellRowProps<'a> {
    pub label: &'a str,
    pub input: Option<&'a str>,
    pub exit_code: Option<i32>,
    pub output_head: Option<&'a str>,
    pub output_tail: Option<&'a str>,
    pub output_omitted_lines: Option<u64>,
}

pub(super) fn render_shell_row(props: &ShellRowProps<'_>, env: &ToolRowEnv<'_>) -> AnyElement {
    let ShellRowProps {
        label,
        input,
        exit_code,
        output_head,
        output_tail,
        output_omitted_lines,
    } = *props;
    let (palette, expanded) = (env.palette, env.detail_expanded);
    let body = format_shell_output(
        output_head,
        output_tail,
        env.output_summary,
        output_omitted_lines,
    );
    let has_body = !body.is_empty();
    let is_mcp = is_mcp_tool_label(label);
    let (first_cmd_line, is_multiline) = format_shell_header_line(label, is_mcp);
    let full_cmd = if is_mcp {
        strip_mcp_prefix(label)
    } else {
        strip_leading_shell_prompt(label)
    };
    let is_long_cmd = full_cmd.chars().count() > 56;
    let distinct_input = filled(input).filter(|input| {
        !input.eq_ignore_ascii_case(label.trim())
            && !input.eq_ignore_ascii_case(strip_mcp_prefix(label))
    });
    let has_drawer_content = has_body || distinct_input.is_some();
    let expandable = has_drawer_content || is_multiline || is_long_cmd;
    let failed = exit_code.is_some_and(|c| c != 0) || env.has_failed();
    let (dot_color, status_label) = shell_status(exit_code, env.tool_state, palette);
    let error_line = shell_error_line(&body).filter(|_| failed && !expanded);
    let cmd_color = if is_mcp && !env.is_live() {
        palette.text_primary
    } else {
        env.text_color()
    };
    let mcp_inline_arg = distinct_input
        .filter(|_| is_mcp)
        .and_then(|input| filled(input.lines().next()));
    let show_full_header = expandable && expanded;
    let cmd_display = if show_full_header && !full_cmd.is_empty() {
        full_cmd
    } else {
        first_cmd_line.as_str()
    };

    let header = h_flex()
        .id(SharedString::from(env.toggle_key()))
        .w_full()
        .min_w_0()
        .when(!show_full_header, |d| d.h(px(26.0)).items_center())
        .when(show_full_header, |d| {
            d.min_h(px(26.0)).py(px(4.0)).items_start()
        })
        .px(px(6.0))
        .gap(px(7.0))
        .rounded(px(6.0))
        .when(expandable, |row| toggles_io(row, env))
        .child(
            div()
                .flex_shrink_0()
                .when(show_full_header, |d| d.pt(px(2.0)))
                .child(
                    Icon::new(if is_mcp {
                        AssetIcon::Plug
                    } else {
                        AssetIcon::Terminal
                    })
                    .size(px(12.5))
                    .text_color(dot_color),
                ),
        )
        .child(
            env.moving_text(cmd_display, cmd_color)
                .min_w_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .map(|text| {
                    if show_full_header {
                        text.flex_1().whitespace_normal().line_height(px(17.5))
                    } else if mcp_inline_arg.is_some() {
                        text.flex_shrink_0().truncate()
                    } else {
                        text.flex_1().truncate()
                    }
                }),
        )
        .when_some(mcp_inline_arg, |row, arg| {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(arg.to_owned()),
            )
        })
        .when(!status_label.is_empty(), |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(if exit_code == Some(0) {
                        palette.success
                    } else if exit_code.is_some() || env.has_failed() {
                        palette.danger.opacity(0.75)
                    } else if env.is_live() {
                        palette.accent
                    } else {
                        palette.text_muted
                    })
                    .child(status_label),
            )
        })
        .when(expandable, |d| {
            d.child(
                fold_icon(expanded)
                    .size(px(11.0))
                    .text_color(palette.text_dim),
            )
        });

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(3.0))
        .child(header)
        .when_some(error_line, |d, line| {
            let dbg = format!("shell-error-line-{}", env.item_id);
            d.child(
                div()
                    .debug_selector(move || dbg)
                    .pl(px(25.5))
                    .pr(px(6.0))
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5))
                    .text_color(palette.danger.opacity(0.85))
                    .child(line.to_owned()),
            )
        })
        .when(has_drawer_content && expanded, |d| {
            d.child(render_tool_io_drawer(
                distinct_input,
                has_body.then_some(body.as_str()),
                failed,
                palette,
            ))
        })
        .into_any_element()
}

fn shell_status(
    exit_code: Option<i32>,
    tool_state: Option<ToolState>,
    palette: &SagePalette,
) -> (Hsla, String) {
    match (exit_code, tool_state) {
        (Some(0), _) => (palette.success, "exit 0".to_owned()),
        (Some(c), _) => (palette.danger.opacity(0.75), format!("exit {c}")),
        (None, Some(ToolState::Completed)) => (palette.success, String::new()),
        (None, Some(ToolState::InProgress | ToolState::Pending)) => (palette.accent, String::new()),
        (None, Some(ToolState::Failed)) => (palette.danger.opacity(0.75), "failed".to_owned()),
        (None, Some(ToolState::WaitingForApproval)) => {
            (palette.warning, "Waiting for approval".to_owned())
        }
        _ => (
            palette.text_muted,
            tool_state_word(tool_state).unwrap_or_default().to_owned(),
        ),
    }
}

fn format_shell_output(
    head: Option<&str>,
    tail: Option<&str>,
    summary: Option<&str>,
    omitted: Option<u64>,
) -> String {
    let mut out = String::new();
    match (
        head.filter(|s| !s.is_empty()),
        tail.filter(|s| !s.is_empty()),
    ) {
        (Some(h), Some(t)) => {
            out.push_str(h.trim_end());
            if let Some(n) = omitted.filter(|&n| n > 0) {
                out.push_str(&format!("\n… {n} lines hidden"));
            }
            out.push('\n');
            out.push_str(t.trim_end());
        }
        (Some(s), None) | (None, Some(s)) => out.push_str(s.trim_end()),
        (None, None) => {
            if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
                out.push_str(s.trim_end());
            }
        }
    }
    if out.chars().count() > MAX_SHELL_OUTPUT_CHARS {
        let mut clipped: String = out.chars().take(MAX_SHELL_OUTPUT_CHARS).collect();
        clipped.push_str("\n…");
        clipped
    } else {
        out
    }
}
