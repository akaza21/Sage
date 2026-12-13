//! Collapsible Shell command card with live left-to-right shimmer and bounded output preview.

use gpui::{
    AnyElement, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;

use super::ChatPane;
use super::display_prefs::toggle_disclosure;
use super::shimmer::render_shimmer_text;
use super::tool_rows::is_tool_live;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_SHELL_OUTPUT_CHARS: usize = 1200;

pub(super) struct ShellRowProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub label: &'a str,
    pub summary: Option<&'a str>,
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
        summary,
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
        summary.or(output_summary),
        output_omitted_lines,
    );
    let has_body = !body.is_empty();
    let (first_cmd_line, is_multiline) = {
        let mut lines = label.lines().map(str::trim).filter(|l| !l.is_empty());
        match (lines.next(), lines.next()) {
            (Some(first), Some(_)) => (format!("$ {first} …"), true),
            (Some(first), None) => (format!("$ {first}"), false),
            (None, _) => ("$ (command)".to_owned(), false),
        }
    };
    let expandable = has_body || is_multiline;
    let live = is_tool_live(tool_state);
    let (dot_color, status_label) = shell_status(exit_code, tool_state, palette);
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
    } else {
        palette.text_secondary
    };

    let header = h_flex()
        .id(SharedString::from(key))
        .h(px(26.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .overflow_hidden()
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
            Icon::new(AssetIcon::Terminal)
                .size(px(12.5))
                .text_color(dot_color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(cmd_base)
                .child(render_shimmer_text(
                    &first_cmd_line,
                    live,
                    shimmer_phase,
                    cmd_base,
                    glow,
                )),
        )
        .when(!status_label.is_empty(), |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(if exit_code == Some(0) {
                        palette.success
                    } else if exit_code.is_some() || tool_state == Some(ToolState::Failed) {
                        palette.danger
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
        .gap(px(3.0))
        .child(header)
        .when(expandable && shell_expanded, |d| {
            let mut drawer = v_flex()
                .ml(px(14.0))
                .px(px(10.0))
                .py(px(7.0))
                .gap(px(6.0))
                .rounded(px(8.0))
                .bg(palette.window)
                .border_1()
                .border_color(palette.hairline)
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .line_height(px(17.0));
            if is_multiline {
                drawer = drawer.child(
                    div()
                        .whitespace_normal()
                        .text_color(palette.text_secondary)
                        .child(label.trim().to_owned()),
                );
            }
            if has_body {
                drawer = drawer.child(
                    div()
                        .whitespace_normal()
                        .text_color(palette.text_muted)
                        .child(body),
                );
            }
            d.child(drawer)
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
        (Some(c), _) => (palette.danger, format!("exit {c}")),
        (None, Some(ToolState::Completed)) => (palette.success, String::new()),
        (None, Some(ToolState::InProgress | ToolState::Pending)) => {
            (palette.accent, "running".to_owned())
        }
        (None, Some(ToolState::Failed)) => (palette.danger, "failed".to_owned()),
        (None, Some(ToolState::WaitingForApproval)) => (palette.warning, "approval".to_owned()),
        _ => (palette.text_muted, String::new()),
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
