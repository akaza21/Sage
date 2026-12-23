//! Collapsible Shell command card with live left-to-right shimmer and bounded output preview.

use gpui::{
    AnyElement, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::ChatPane;
use super::display_prefs::{is_tool_live, shell_error_line, toggle_disclosure};
use super::format::{
    format_shell_header_line, is_mcp_tool_label, strip_leading_shell_prompt, strip_mcp_prefix,
};
use super::shimmer::render_shimmer_text;
use super::tool_detail::render_tool_io_drawer;
use super::tool_wording::tool_state_word;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_SHELL_OUTPUT_CHARS: usize = 1200;

pub(super) struct ShellRowProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub label: &'a str,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
    pub exit_code: Option<i32>,
    pub output_head: Option<&'a str>,
    pub output_tail: Option<&'a str>,
    pub output_omitted_lines: Option<u64>,
    pub tool_state: Option<ToolState>,
    pub shell_expanded: bool,
    pub shell_default_expanded: bool,
    pub shimmer_phase: f32,
}

pub(super) fn render_shell_row(
    props: &ShellRowProps<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let ShellRowProps {
        slot_tag,
        item_id,
        label,
        input_summary,
        output_summary,
        exit_code,
        output_head,
        output_tail,
        output_omitted_lines,
        tool_state,
        shell_expanded,
        shell_default_expanded,
        shimmer_phase,
    } = *props;
    let body = format_shell_output(
        output_head,
        output_tail,
        output_summary,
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
    let distinct_input = input_summary.map(str::trim).filter(|s| {
        !s.is_empty()
            && !s.eq_ignore_ascii_case(label.trim())
            && !s.eq_ignore_ascii_case(strip_mcp_prefix(label))
    });
    let drawer_input = distinct_input;
    let has_drawer_content = has_body || drawer_input.is_some();
    let expandable = has_drawer_content || is_multiline || is_long_cmd;
    let live = is_tool_live(tool_state);
    let failed = exit_code.is_some_and(|c| c != 0) || tool_state == Some(ToolState::Failed);
    let (dot_color, status_label) = shell_status(exit_code, tool_state, palette);
    let error_line = shell_error_line(&body).filter(|_| failed && !shell_expanded);
    let hover = palette.row_hover;
    let key = format!("{slot_tag}-sh-{item_id}");
    let (toggle_pane, toggle_key) = (pane.clone(), key.clone());
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let cmd_base = if live {
        palette.text_muted
    } else if is_mcp {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let mcp_inline_arg = if is_mcp {
        distinct_input.and_then(|s| s.lines().next().map(str::trim).filter(|l| !l.is_empty()))
    } else {
        None
    };

    let show_full_header = expandable && shell_expanded;
    let cmd_display = if show_full_header && !full_cmd.is_empty() {
        full_cmd
    } else {
        first_cmd_line.as_str()
    };

    let header = h_flex()
        .id(SharedString::from(key))
        .w_full()
        .min_w_0()
        .when(!show_full_header, |d| d.h(px(26.0)).items_center())
        .when(show_full_header, |d| {
            d.min_h(px(26.0)).py(px(4.0)).items_start()
        })
        .px(px(6.0))
        .gap(px(7.0))
        .rounded(px(6.0))
        .when(expandable, |row| {
            row.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    toggle_pane.update(cx, |this, cx| {
                        toggle_disclosure(
                            &mut this.shell_overrides,
                            &toggle_key,
                            shell_default_expanded,
                        );
                        cx.notify();
                    });
                })
        })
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
            div()
                .when(mcp_inline_arg.is_none() || show_full_header, |d| d.flex_1())
                .when(mcp_inline_arg.is_some() && !show_full_header, |d| {
                    d.flex_shrink_0()
                })
                .min_w_0()
                .when(!show_full_header, |d| d.truncate())
                .when(show_full_header, |d| d.whitespace_normal())
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .when(show_full_header, |d| d.line_height(px(17.5)))
                .text_color(cmd_base)
                .child(render_shimmer_text(
                    cmd_display,
                    live,
                    shimmer_phase,
                    cmd_base,
                    glow,
                )),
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
                    } else if exit_code.is_some() || tool_state == Some(ToolState::Failed) {
                        palette.danger.opacity(0.75)
                    } else if live {
                        palette.accent
                    } else {
                        palette.text_muted
                    })
                    .child(status_label),
            )
        })
        .when(expandable, |d| {
            d.child(
                Icon::new(if shell_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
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
            let dbg = format!("shell-error-line-{item_id}");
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
        .when(has_drawer_content && shell_expanded, |d| {
            d.child(render_tool_io_drawer(
                drawer_input,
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
