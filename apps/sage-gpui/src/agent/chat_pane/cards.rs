//! Transcript tool cards: flat collapsible Shell command rows and grouped tool-family runs.

use gpui::{
    AnyElement, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ToolPresentation};

use super::ChatPane;
use super::format::ToolRunGroup;
use crate::agent::render_tool_row;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_SHELL_OUTPUT_CHARS: usize = 1200;

/// Renders a single tool call: flat collapsible Shell row for `Execute`, quiet row otherwise.
pub(super) fn render_tool_item(
    slot_tag: &str,
    item_id: &str,
    presentation: &ToolPresentation,
    tool_state: Option<ToolState>,
    shell_expanded: bool,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let ToolPresentation::Execute {
        label,
        summary,
        exit_code,
        output_head,
        output_tail,
        output_omitted_lines,
        ..
    } = presentation
    else {
        return render_tool_row(presentation, tool_state, palette).into_any_element();
    };
    let body = format_shell_output(
        output_head.as_ref().map(|s| s.as_str()),
        output_tail.as_ref().map(|s| s.as_str()),
        summary.as_ref().map(|s| s.as_str()),
        *output_omitted_lines,
    );
    let has_body = !body.is_empty();
    let (dot_color, status_label) = shell_status(*exit_code, tool_state, palette);
    let hover = palette.row_hover;
    let key = format!("{slot_tag}-sh-{item_id}");
    let toggle_pane = pane.clone();
    let toggle_key = key.clone();

    let first_cmd_line = {
        let mut lines = label
            .as_str()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty());
        match (lines.next(), lines.next()) {
            (Some(first), Some(_)) => format!("$ {first} …"),
            (Some(first), None) => format!("$ {first}"),
            (None, _) => "$ (command)".to_owned(),
        }
    };
    let header = h_flex()
        .id(SharedString::from(key))
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .overflow_hidden()
        .rounded(px(7.0))
        .when(has_body, |row| {
            row.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    toggle_pane.update(cx, |this, cx| {
                        if !this.expanded_shells.remove(&toggle_key) {
                            this.expanded_shells.insert(toggle_key.clone());
                        }
                        cx.notify();
                    });
                })
        })
        .child(
            div()
                .size(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(dot_color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .child(first_cmd_line),
        )
        .when(!status_label.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(status_label),
            )
        })
        .when(has_body, |d| {
            d.child(
                Icon::new(if shell_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.0))
                .text_color(palette.text_muted),
            )
        });

    v_flex()
        .gap(px(4.0))
        .child(header)
        .when(has_body && shell_expanded, |d| {
            d.child(
                div()
                    .ml(px(14.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.hairline)
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .text_color(palette.text_muted)
                    .child(body),
            )
        })
        .into_any_element()
}

/// Renders a grouped family run (`Edited 3 files`, `Explored 5 files`, etc.) or single item.
pub(super) fn render_tool_group(
    pane_ref: &ChatPane,
    group_key: String,
    group: &ToolRunGroup<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    if group.items.len() == 1 {
        let item = group.items[0];
        if let ItemContent::ToolCall { presentation, .. } = &item.content {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_open = pane_ref.expanded_shells.contains(&sh_key);
            return render_tool_item(
                slot_tag,
                item.id.as_str(),
                presentation,
                item.tool_state,
                sh_open,
                pane,
                palette,
            );
        }
        return div().into_any_element();
    }
    let open = pane_ref.expanded_tool_groups.contains(&group_key);
    let label = group.family.group_label(group.items.len());
    let hover = palette.row_hover;
    let toggle_pane = pane.clone();
    let toggle_key = group_key.clone();

    let mut box_el = v_flex().gap(px(2.0)).child(
        h_flex()
            .id(SharedString::from(group_key))
            .h(px(26.0))
            .px(px(6.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                toggle_pane.update(cx, |this, cx| {
                    if !this.expanded_tool_groups.remove(&toggle_key) {
                        this.expanded_tool_groups.insert(toggle_key.clone());
                    }
                    cx.notify();
                });
            })
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.0))
                .text_color(palette.text_muted),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_secondary)
                    .child(label),
            ),
    );
    if open {
        let mut inner = v_flex()
            .pl(px(12.0))
            .border_l_1()
            .border_color(palette.hairline)
            .gap(px(2.0));
        for item in &group.items {
            if let ItemContent::ToolCall { presentation, .. } = &item.content {
                inner = inner.child(render_tool_row(presentation, item.tool_state, palette));
            }
        }
        box_el = box_el.child(inner);
    }
    box_el.into_any_element()
}

fn shell_status(
    exit_code: Option<i32>,
    tool_state: Option<ToolState>,
    palette: &SagePalette,
) -> (Hsla, String) {
    match (exit_code, tool_state) {
        (Some(0), _) => (palette.success, "ok".to_owned()),
        (Some(c), _) => (palette.text_muted, format!("exit {c}")),
        (None, Some(ToolState::InProgress | ToolState::Pending)) => {
            (palette.accent, "running".to_owned())
        }
        (None, Some(ToolState::Failed)) => (palette.text_muted, "failed".to_owned()),
        (None, Some(ToolState::WaitingForApproval)) => (palette.warning, "approval".to_owned()),
        _ => (palette.text_dim, String::new()),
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
