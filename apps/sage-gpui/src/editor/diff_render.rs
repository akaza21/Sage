//! Virtualized Unified & Split diff row renderers consuming precomputed `PreparedDiff`.

use gpui::{AnyElement, ClipboardItem, Context, Div, SharedString, div, list, prelude::*, px};
use gpui_component::h_flex;
use sage_git::diff::GitDiffScope;

use crate::theme::SagePalette;

use super::diff_inline::{empty_notice, render_inline_comment_box, render_prepared_spans};
use super::diff_model::{DiffLineKind, PreparedDiffRow, PreparedSplitCell};
use super::diff_tab::DiffTabView;

pub(super) const MAX_DIFF_LINES: usize = 2_000;

pub(super) fn render_diff_content(
    view: &DiffTabView,
    palette: SagePalette,
    mono_font: &SharedString,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    if let Some(err) = &view.load_error {
        return empty_notice(format!("Unable to load diff: {err}"), palette, true);
    }
    let Some(diff) = &view.diff else {
        if view.loading {
            return div()
                .flex_1()
                .size_full()
                .p(px(16.0))
                .child(crate::loading::render_list_skeleton(
                    format!("ed-diff-sk-{}", view.tab_id),
                    6,
                    palette,
                    true,
                ))
                .into_any_element();
        }
        return empty_notice("No diff loaded.".into(), palette, false);
    };
    if diff.binary {
        return empty_notice(
            "Binary file — inline diff unavailable.".into(),
            palette,
            false,
        );
    }
    if diff.hunks.is_empty() {
        let msg = match view.scope {
            Some(GitDiffScope::Staged) => "No staged diff hunks for this file.",
            Some(GitDiffScope::Unstaged) => "No unstaged diff hunks for this file.",
            None => "No working-tree diff hunks for this file.",
        };
        return empty_notice(msg.into(), palette, false);
    }
    let min_content_w = view.prepared.as_ref().map_or(600.0, |p| {
        if view.split_mode {
            (p.max_chars as f32 * 14.5 + 160.0).max(760.0)
        } else {
            (p.max_chars as f32 * 7.4 + 140.0).max(600.0)
        }
    });
    let mono = mono_font.clone();
    let virtual_list = list(
        view.list_state.clone(),
        cx.processor(move |view, ix, _, cx| render_virtual_diff_row(view, ix, palette, &mono, cx)),
    )
    .size_full();
    crate::mermaid::highlight::axis_locked_hscroll_box(
        format!("diff-hscroll-{}", view.tab_id),
        crate::mermaid::highlight::HScrollHeight::Fill,
        Some(palette.card),
        0.0,
        None,
        div()
            .min_w(px(min_content_w))
            .w_full()
            .h_full()
            .child(virtual_list)
            .into_any_element(),
    )
}

pub(super) fn render_virtual_diff_row(
    view: &DiffTabView,
    virtual_idx: usize,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let Some(prepared) = &view.prepared else {
        return div().into_any_element();
    };
    let anchor = prepared.comment_anchor_index(view.comment_line);
    if let Some(anchor_idx) = anchor
        && virtual_idx == anchor_idx + 1
    {
        let line_no = view.comment_line.map_or(1, |(_, ln)| ln);
        return render_inline_comment_box(view, line_no, palette, cx);
    }
    let row_idx = match anchor {
        Some(anchor_idx) if virtual_idx > anchor_idx + 1 => virtual_idx - 1,
        _ => virtual_idx,
    };
    let Some(row) = prepared.rows.get(row_idx) else {
        return div().into_any_element();
    };
    let selected = view.selected_row == Some(row_idx);

    match row {
        PreparedDiffRow::Banner { message } => div()
            .w_full()
            .px_3()
            .py_1()
            .bg(palette.subcard)
            .border_b_1()
            .border_color(palette.hairline)
            .text_xs()
            .text_color(palette.warning)
            .child(message.clone())
            .into_any_element(),
        PreparedDiffRow::HunkHeader { header } => div()
            .w_full()
            .px_3()
            .py_1()
            .bg(palette.subcard)
            .border_t_1()
            .border_b_1()
            .border_color(palette.hairline)
            .font_family(mono.clone())
            .text_xs()
            .text_color(palette.accent_text)
            .child(header.clone())
            .into_any_element(),
        PreparedDiffRow::Unified {
            row_key,
            line_no,
            old_line,
            new_line,
            kind,
            spans,
            raw_text,
        } => {
            let commented = view.comment_line == Some((*row_key, *line_no));
            render_unified_row(
                row_idx, *row_key, *line_no, *old_line, *new_line, *kind, spans, raw_text,
                commented, selected, palette, mono, cx,
            )
        }
        PreparedDiffRow::Split {
            row_key,
            line_no,
            left,
            right,
        } => {
            let commented = view.comment_line == Some((*row_key, *line_no));
            render_split_row(
                row_idx,
                *row_key,
                *line_no,
                left.as_ref(),
                right.as_ref(),
                commented,
                selected,
                palette,
                mono,
                cx,
            )
        }
    }
}

#[expect(clippy::too_many_arguments, reason = "Virtualized unified diff row")]
fn render_unified_row(
    row_idx: usize,
    row_key: usize,
    line_no: u32,
    old_line: Option<u32>,
    new_line: Option<u32>,
    kind: DiffLineKind,
    spans: &[(bool, SharedString)],
    raw_text: &SharedString,
    commented: bool,
    selected: bool,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (bg, marker, marker_color, is_add) = match kind {
        DiffLineKind::Added => (Some(p.diff_add_bg), "+", p.success, Some(true)),
        DiffLineKind::Removed => (Some(p.diff_del_bg), "-", p.danger, Some(false)),
        DiffLineKind::Context => (None, " ", p.text_muted, None),
    };
    let copy_txt = raw_text.clone();
    let hover = p.row_hover;

    let row_grp = SharedString::from(format!("diff-uni-grp-{row_idx}"));
    h_flex()
        .id(("diff-uni", row_idx))
        .group(row_grp.clone())
        .w_full()
        .min_h(px(20.0))
        .font_family(mono.clone())
        .text_xs()
        .line_height(px(20.0))
        .when_some(bg, |this, color| this.bg(color))
        .when(selected, |this| this.bg(p.row_selected))
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_row(row_idx, cx);
        }))
        .child(comment_gutter_btn(
            "uni-cmt", row_key, line_no, commented, row_grp, p, cx,
        ))
        .child(line_num(old_line, 40.0, false, p))
        .child(line_num(new_line, 40.0, true, p))
        .child(
            div()
                .w(px(18.0))
                .text_center()
                .text_color(marker_color)
                .flex_shrink_0()
                .child(marker),
        )
        .child(render_prepared_spans(spans, is_add, p))
        .when(selected, |row| {
            row.child(copy_line_chip(("uni-cpy", row_idx), copy_txt, p, cx))
        })
        .into_any_element()
}

#[expect(clippy::too_many_arguments, reason = "Virtualized split diff row")]
fn render_split_row(
    row_idx: usize,
    row_key: usize,
    line_no: u32,
    left: Option<&PreparedSplitCell>,
    right: Option<&PreparedSplitCell>,
    commented: bool,
    selected: bool,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let hover = p.row_hover;
    let copy_txt = right
        .or(left)
        .map(|c| c.raw_text.clone())
        .unwrap_or_default();

    let row_grp = SharedString::from(format!("diff-sbs-grp-{row_idx}"));
    h_flex()
        .id(("diff-sbs", row_idx))
        .group(row_grp.clone())
        .w_full()
        .min_h(px(20.0))
        .items_stretch()
        .font_family(mono.clone())
        .text_xs()
        .line_height(px(20.0))
        .when(selected, |this| this.bg(p.row_selected))
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_row(row_idx, cx);
        }))
        .child(comment_gutter_btn(
            "sbs-cmt", row_key, line_no, commented, row_grp, p, cx,
        ))
        .child(render_split_cell(left, true, p))
        .child(div().w(px(1.0)).h_full().bg(p.hairline).flex_shrink_0())
        .child(render_split_cell(right, false, p))
        .when(selected, |row| {
            row.child(copy_line_chip(("sbs-cpy", row_idx), copy_txt, p, cx))
        })
        .into_any_element()
}

fn render_split_cell(
    cell: Option<&PreparedSplitCell>,
    is_left: bool,
    palette: SagePalette,
) -> AnyElement {
    let Some(cell) = cell else {
        return div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(palette.subcard)
            .into_any_element();
    };
    let (bg, is_add) = match (is_left, cell.kind) {
        (true, DiffLineKind::Removed) => (Some(palette.diff_del_bg), Some(false)),
        (false, DiffLineKind::Added) => (Some(palette.diff_add_bg), Some(true)),
        _ => (None, None),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .when_some(bg, |this, color| this.bg(color))
        .child(line_num(cell.line_no, 38.0, true, palette))
        .child(render_prepared_spans(&cell.spans, is_add, palette))
        .into_any_element()
}

fn comment_gutter_btn(
    tag: &'static str,
    row_key: usize,
    line_no: u32,
    commented: bool,
    row_grp: SharedString,
    p: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    // S-026: keep the comment `+` gutter affordance hover-only unless commented so context and
    // removed lines never look like added lines.
    h_flex()
        .id((tag, row_key))
        .w(px(18.0))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(10.5))
        .text_color(if commented { p.accent } else { p.text_dim })
        .when(commented, |d| d.bg(p.accent_surface))
        .when(!commented, |d| {
            d.opacity(0.0).group_hover(row_grp, |s| s.opacity(1.0))
        })
        .hover(move |s| s.text_color(p.accent))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_comment_line(row_key, line_no, cx);
        }))
        .child("+")
        .into_any_element()
}

fn copy_line_chip(
    id: (&'static str, usize),
    text: SharedString,
    p: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    div()
        .id(id)
        .px_1p5()
        .mr_1()
        .rounded(px(4.0))
        .bg(p.fill_soft)
        .text_size(px(10.0))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .flex_shrink_0()
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            this.state.update(cx, |st, cx| {
                st.push_toast("Copied diff line.", false);
                cx.notify();
            });
        }))
        .child("Copy")
        .into_any_element()
}

fn line_num(num: Option<u32>, width: f32, border_right: bool, palette: SagePalette) -> Div {
    div()
        .w(px(width))
        .pr_2()
        .text_right()
        .text_color(palette.text_dim)
        .flex_shrink_0()
        .when(border_right, |d| {
            d.border_r_1().border_color(palette.hairline)
        })
        .child(num.map_or_else(String::new, |n| n.to_string()))
}
