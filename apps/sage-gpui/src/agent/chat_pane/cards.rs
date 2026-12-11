//! Transcript tool cards: Shell execution output and Files edited in this turn.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{FileChangeProjection, FileOperation, ToolPresentation};
use sage_domain::resource::ResourceRef;

use super::items::subcard_box;
use crate::agent::render_tool_row;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_SHELL_OUTPUT_CHARS: usize = 1200;

/// Renders a `ToolCall` item: rich monospace `Shell` card for `Execute`, compact row otherwise.
pub(super) fn render_tool_item(
    presentation: &ToolPresentation,
    tool_state: Option<ToolState>,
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
    let (status_label, status_color) = shell_status(*exit_code, tool_state, palette);
    let header = h_flex()
        .h(px(32.0))
        .px(px(12.0))
        .gap(px(8.0))
        .items_center()
        .when(!body.is_empty(), |d| {
            d.border_b_1().border_color(palette.hairline)
        })
        .child(
            Icon::new(IconName::SquareTerminal)
                .size(px(13.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child("Shell"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(palette.text_body)
                .child(label.as_str().to_owned()),
        )
        .when(!status_label.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(status_color)
                    .child(status_label),
            )
        });

    subcard_box(palette)
        .child(header)
        .when(!body.is_empty(), |d| {
            d.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .text_color(palette.text_muted)
                    .child(body),
            )
        })
        .into_any_element()
}

fn shell_status(
    exit_code: Option<i32>,
    tool_state: Option<ToolState>,
    palette: &SagePalette,
) -> (String, Hsla) {
    match (exit_code, tool_state) {
        (Some(0), _) => ("ok".to_owned(), palette.success),
        (Some(c), _) => (format!("exit {c}"), palette.danger),
        (None, Some(ToolState::InProgress | ToolState::Pending)) => {
            ("running".to_owned(), palette.accent_text)
        }
        (None, Some(ToolState::Failed)) => ("failed".to_owned(), palette.danger),
        (None, Some(ToolState::WaitingForApproval)) => ("approval".to_owned(), palette.warning),
        _ => (String::new(), palette.text_muted),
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

/// Renders the `Files edited in this turn` card with clickable review & peek rows.
pub(super) fn render_file_edits_card(
    changes: &[FileChangeProjection],
    truncated: bool,
    slot_tag: &str,
    item_id: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let total_add: u32 = changes.iter().filter_map(|c| c.additions).sum();
    let total_del: u32 = changes.iter().filter_map(|c| c.deletions).sum();
    let mut card = subcard_box(palette).child(
        h_flex()
            .h(px(36.0))
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Files edited in this turn"),
            )
            .when(total_add > 0 || total_del > 0, |d| {
                d.child(
                    h_flex()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .child(
                            div()
                                .text_color(palette.success)
                                .child(format!("+{total_add}")),
                        )
                        .child(
                            div()
                                .text_color(palette.danger)
                                .child(format!("−{total_del}")),
                        ),
                )
            }),
    );

    for (idx, ch) in changes.iter().enumerate() {
        card = card.child(render_file_edit_row(
            ch,
            format!("fedit-{slot_tag}-{item_id}-{idx}"),
            format!("fpeek-{slot_tag}-{item_id}-{idx}"),
            state,
            palette,
        ));
    }

    if truncated {
        card = card.child(
            div()
                .px(px(12.0))
                .py(px(6.0))
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Additional edits truncated."),
        );
    }
    card.into_any_element()
}

fn render_file_edit_row(
    ch: &FileChangeProjection,
    row_id: String,
    peek_id: String,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let (path_text, clickable) = match &ch.resource {
        SafeResourceLocation::Resource { resource } => (
            resource.relative_path.as_str().to_owned(),
            Some(ResourceRef {
                root_id: resource.root_id.as_str().to_owned(),
                relative_path: resource.relative_path.as_str().to_owned(),
            }),
        ),
        SafeResourceLocation::Unavailable { label, .. } => (label.as_str().to_owned(), None),
    };
    let (op_tag, op_color) = match ch.operation {
        FileOperation::Created => ("A", palette.success),
        FileOperation::Updated => ("M", palette.accent),
        FileOperation::Deleted => ("D", palette.danger),
    };
    let review_st = state.clone();
    let review_res = clickable.clone();
    let peek_st = state.clone();
    let hover_bg = palette.row_hover;

    h_flex()
        .id(SharedString::from(row_id))
        .h(px(30.0))
        .px(px(12.0))
        .gap(px(8.0))
        .items_center()
        .when(review_res.is_some(), |d| {
            d.cursor_pointer().hover(move |s| s.bg(hover_bg))
        })
        .on_click(move |_, _, cx| {
            if let Some(res) = review_res.clone() {
                review_st.update(cx, |s, cx| s.enter_editor_review_for_file(res, cx));
            }
        })
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(op_color)
                .child(op_tag),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .child(path_text),
        )
        .when_some(ch.additions, |d, a| {
            d.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.success)
                    .child(format!("+{a}")),
            )
        })
        .when_some(ch.deletions, |d, del| {
            d.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.danger)
                    .child(format!("−{del}")),
            )
        })
        .when_some(clickable, |d, res| {
            d.child(
                Button::new(SharedString::from(peek_id))
                    .icon(IconName::Eye)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Peek file in right pane")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        peek_st.update(cx, |s, cx| {
                            s.peek_file_in_right_pane(res.clone(), cx);
                        });
                    }),
            )
        })
}
