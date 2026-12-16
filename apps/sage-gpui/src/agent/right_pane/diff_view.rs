//! Virtualized Unified & Split diff renderer for Agent Mode right pane (`R01–R04`).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, list, prelude::*, px,
};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::agent::widgets::{OpenInEditorMode, open_in_editor_button};
use crate::editor::diff_model::{DiffLineKind, PreparedDiffRow, PreparedSplitCell};
use crate::theme::SagePalette;

use super::diff_actions::render_inline_comment_box;
use super::{AgentRightPane, notice_row};

pub(super) fn render_diff_panel(
    pane: &AgentRightPane,
    changes: &[FileChange],
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let Some(ch) = changes.get(pane.selected_change_idx) else {
        return notice_row("Select a file to view its diff.", p);
    };
    let mono = cx.theme().mono_font_family.clone();
    let editor_st = pane.state.clone();
    let editor_res = ch.resource.clone();
    let refreshing = pane.is_diff_loading() && pane.diff_cache.is_some();
    let first_hunk = pane
        .diff_cache
        .as_ref()
        .and_then(|(_, r)| r.as_ref().ok())
        .and_then(|d| d.hunks.first())
        .map(|h| h.header.clone());

    let header = h_flex()
        .h(px(34.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(p.hairline)
        .font_family(mono.clone())
        .text_size(px(11.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text_secondary)
                .child(ch.resource.relative_path.clone()),
        )
        .when(refreshing, |d| {
            d.child(div().text_color(p.text_muted).child("Refreshing…"))
        })
        .when_some(first_hunk, |d, h| {
            d.child(
                div()
                    .text_color(p.text_muted)
                    .truncate()
                    .max_w(px(150.0))
                    .child(h),
            )
        })
        .child(open_in_editor_button(
            "rp-open-file-editor",
            Some(editor_res),
            OpenInEditorMode::Review,
            editor_st,
        ));

    let body = match pane.diff_cache.as_ref().map(|(_, r)| r) {
        Some(Ok(d)) if d.binary => notice_row("Binary file — inline diff unavailable.", p),
        Some(Ok(d)) if d.hunks.is_empty() => notice_row("No diff hunks for this scope.", p),
        Some(Ok(_)) => {
            let palette = *p;
            let split = pane.effective_split(expanded);
            let min_w = pane.diff_prepared.as_ref().map_or(400.0, |(_, prep)| {
                if split {
                    (prep.max_chars as f32 * 13.5 + 140.0).max(520.0)
                } else {
                    (prep.max_chars as f32 * 7.2 + 110.0).max(400.0)
                }
            });
            let ent = cx.entity();
            let mono_row = mono.clone();
            let virtual_list = list(pane.diff_list_state.clone(), move |ix, _, cx| {
                let p_ref = ent.read(cx);
                render_rp_diff_row(p_ref, ix, &mono_row, palette, &ent)
            })
            .size_full();
            let content = div()
                .min_w(px(min_w))
                .w_full()
                .h_full()
                .when(expanded, |d| d.pb(px(64.0)))
                .child(virtual_list)
                .into_any_element();
            crate::mermaid::highlight::axis_locked_hscroll_box(
                "rp-diff-hscroll",
                crate::mermaid::highlight::HScrollHeight::Fill,
                None,
                0.0,
                None,
                content,
            )
        }
        Some(Err(err)) => notice_row(&format!("Unable to load diff: {err}"), p),
        None => h_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .text_xs()
            .text_color(p.text_muted)
            .child(crate::loading::render_spinner(
                "rp-diff-load-spin",
                crate::loading::SpinnerSize::Xs,
                p.text_muted,
                true,
            ))
            .child("Loading diff…")
            .into_any_element(),
    };

    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(body)
        .into_any_element()
}

fn render_rp_diff_row(
    pane: &AgentRightPane,
    virtual_idx: usize,
    mono: &SharedString,
    p: SagePalette,
    ent: &gpui::Entity<AgentRightPane>,
) -> AnyElement {
    let Some((_, prepared)) = &pane.diff_prepared else {
        return div().into_any_element();
    };
    let anchor = prepared.comment_anchor_index(pane.comment_line);
    if let Some(anchor_idx) = anchor
        && virtual_idx == anchor_idx + 1
    {
        let line_no = pane.comment_line.map_or(1, |(_, ln)| ln);
        let e_cancel = ent.clone();
        let e_send = ent.clone();
        return render_rp_comment_inline(pane, line_no, &p, e_cancel, e_send);
    }
    let row_idx = match anchor {
        Some(anchor_idx) if virtual_idx > anchor_idx + 1 => virtual_idx - 1,
        _ => virtual_idx,
    };
    let Some(row) = prepared.rows.get(row_idx) else {
        return div().into_any_element();
    };
    let hover = p.row_hover;
    match row {
        PreparedDiffRow::Banner { message } => div()
            .px(px(12.0))
            .py(px(3.0))
            .bg(p.subcard)
            .text_xs()
            .text_color(p.warning)
            .child(message.clone())
            .into_any_element(),
        PreparedDiffRow::HunkHeader { header } => div()
            .px(px(12.0))
            .py(px(3.0))
            .bg(p.subcard)
            .font_family(mono.clone())
            .text_size(px(11.0))
            .text_color(p.accent_text)
            .child(header.clone())
            .into_any_element(),
        PreparedDiffRow::Unified {
            row_key,
            line_no,
            old_line,
            new_line,
            kind,
            spans,
            ..
        } => {
            let commented = pane.comment_line == Some((*row_key, *line_no));
            let (bg, sign, sfg, is_add) = match kind {
                DiffLineKind::Added => (Some(p.diff_add_bg), "+", p.success, Some(true)),
                DiffLineKind::Removed => (Some(p.diff_del_bg), "-", p.danger, Some(false)),
                DiffLineKind::Context => (None, " ", p.text_muted, None),
            };
            let click_ent = ent.clone();
            let (rk, ln) = (*row_key, *line_no);
            h_flex()
                .id(("rp-uni", row_idx))
                .w_full()
                .min_h(px(20.0))
                .font_family(mono.clone())
                .text_size(px(11.5))
                .line_height(px(20.0))
                .when_some(bg, |d, c| d.bg(c))
                .hover(move |h| h.bg(hover))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    click_ent.update(cx, |t, cx| {
                        t.comment_line = if t.comment_line == Some((rk, ln)) {
                            None
                        } else {
                            Some((rk, ln))
                        };
                        t.sync_diff_list_len();
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .w(px(2.0))
                        .h_full()
                        .when(commented, |d| d.bg(p.accent)),
                )
                .child(line_num_cell(*old_line, 30.0, 6.0, p))
                .child(line_num_cell(*new_line, 30.0, 6.0, p))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .text_color(sfg)
                        .child(sign),
                )
                .child(crate::editor::diff_inline::render_prepared_spans(
                    spans, is_add, p,
                ))
                .into_any_element()
        }
        PreparedDiffRow::Split {
            row_key,
            line_no,
            left,
            right,
        } => {
            let commented = pane.comment_line == Some((*row_key, *line_no));
            let click_ent = ent.clone();
            let (rk, ln) = (*row_key, *line_no);
            h_flex()
                .id(("rp-sbs", row_idx))
                .w_full()
                .min_h(px(20.0))
                .items_stretch()
                .font_family(mono.clone())
                .text_size(px(11.5))
                .line_height(px(20.0))
                .hover(move |h| h.bg(hover))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    click_ent.update(cx, |t, cx| {
                        t.comment_line = if t.comment_line == Some((rk, ln)) {
                            None
                        } else {
                            Some((rk, ln))
                        };
                        t.sync_diff_list_len();
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .w(px(2.0))
                        .h_full()
                        .when(commented, |d| d.bg(p.accent)),
                )
                .child(split_cell(left.as_ref(), true, p))
                .child(div().w(px(1.0)).h_full().bg(p.hairline).flex_shrink_0())
                .child(split_cell(right.as_ref(), false, p))
                .into_any_element()
        }
    }
}

fn render_rp_comment_inline(
    pane: &AgentRightPane,
    line_no: u32,
    p: &SagePalette,
    e_cancel: gpui::Entity<AgentRightPane>,
    e_send: gpui::Entity<AgentRightPane>,
) -> AnyElement {
    let _ = (render_inline_comment_box,);
    v_flex()
        .mx(px(10.0))
        .my(px(6.0))
        .ml(px(34.0))
        .rounded(px(10.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .child(
            div().px(px(10.0)).pt(px(8.0)).pb(px(4.0)).child(
                gpui_component::input::Input::new(&pane.comment_input)
                    .small()
                    .appearance(false),
            ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(8.0))
                .pt(px(2.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(format!("Goes to the agent with line {line_no}")),
                )
                .child(
                    div()
                        .id("rp-comment-cancel")
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .hover(|h| h.bg(p.row_hover))
                        .on_click(move |_, _, cx| {
                            e_cancel.update(cx, |t, cx| {
                                t.comment_line = None;
                                t.sync_diff_list_len();
                                cx.notify();
                            });
                        })
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id("rp-comment-submit")
                        .h(px(26.0))
                        .px(px(12.0))
                        .rounded(px(7.0))
                        .bg(p.accent)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(p.text_inverse)
                        .on_click(move |_, w, cx| {
                            e_send.update(cx, |t, cx| {
                                t.submit_inline_comment(w, cx);
                                t.sync_diff_list_len();
                            });
                        })
                        .child("Comment"),
                ),
        )
        .into_any_element()
}

fn line_num_cell(num: Option<u32>, width: f32, pad_r: f32, p: SagePalette) -> Div {
    div()
        .w(px(width))
        .pr(px(pad_r))
        .flex_shrink_0()
        .text_right()
        .text_color(p.text_dim)
        .child(num.map_or_else(String::new, |n| n.to_string()))
}

fn split_cell(cell: Option<&PreparedSplitCell>, is_left: bool, p: SagePalette) -> AnyElement {
    let Some(cell) = cell else {
        return div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.subcard)
            .into_any_element();
    };
    let (bg, is_add) = match (is_left, cell.kind) {
        (true, DiffLineKind::Removed) => (Some(p.diff_del_bg), Some(false)),
        (false, DiffLineKind::Added) => (Some(p.diff_add_bg), Some(true)),
        _ => (None, None),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .when_some(bg, |d, c| d.bg(c))
        .child(line_num_cell(cell.line_no, 34.0, 8.0, p))
        .child(crate::editor::diff_inline::render_prepared_spans(
            &cell.spans,
            is_add,
            p,
        ))
        .into_any_element()
}
