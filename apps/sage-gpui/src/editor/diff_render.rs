//! Virtualized Unified & Split diff row renderers over a precomputed `PreparedDiff`, generic
//! over the hosting view so Editor Diff tabs and Agent right-pane diffs render identically
//! (line-number columns, hover `+` comment gutter, selected-row Copy chip, inline comment box).

use gpui::{AnyElement, Div, Entity, Hsla, SharedString, canvas, div, list, prelude::*, px};
use gpui_component::{h_flex, v_flex};
use sage_domain::editor::FileDiff;

use crate::theme::SagePalette;
use crate::ui::copy_and_toast;

use super::diff_blocks::{CHANGE_BUTTONS_GROUP, render_change_mark, render_fold_row};
use super::diff_inline::render_prepared_spans;
use super::diff_model::{DiffLineKind, PreparedDiffRow, PreparedSplitCell};
use super::diff_surface::{DiffHost, render_inline_comment_box};

/// Host-specific chrome around the shared virtual diff list.
pub(crate) struct DiffListChrome {
    pub(crate) hscroll_id: SharedString,
    pub(crate) bg: Option<Hsla>,
    pub(crate) bottom_pad: f32,
}

/// Shared diff body: a skeleton until the first load lands, notices for load errors, binary
/// files, and empty diffs, else the virtual row list.
pub(crate) fn render_diff_body<V: DiffHost>(
    host: &V,
    ent: Entity<V>,
    diff: Option<&Result<FileDiff, String>>,
    empty_msg: &'static str,
    chrome: DiffListChrome,
    palette: SagePalette,
    mono: SharedString,
) -> AnyElement {
    let msg = match diff {
        None => {
            return div()
                .flex_1()
                .size_full()
                .p(px(16.0))
                .child(crate::loading::render_list_skeleton(
                    format!("{}-sk", chrome.hscroll_id),
                    6,
                    palette,
                    true,
                ))
                .into_any_element();
        }
        Some(Err(err)) => {
            return empty_notice(format!("Unable to load diff: {err}"), palette, true);
        }
        Some(Ok(d)) if d.binary => "Binary file — inline diff unavailable.",
        Some(Ok(d)) if d.hunks.is_empty() => empty_msg,
        Some(Ok(_)) => return render_diff_list(host, ent, chrome, palette, mono),
    };
    empty_notice(msg.into(), palette, false)
}

fn empty_notice(message: String, palette: SagePalette, is_error: bool) -> AnyElement {
    let (bg, border, fg) = if is_error {
        (palette.danger_surface, palette.danger, palette.text_primary)
    } else {
        (palette.subcard, palette.hairline, palette.text_secondary)
    };
    div()
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .bg(palette.card)
        .child(
            div()
                .px_4()
                .py_3()
                .rounded(px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_sm()
                .text_color(fg)
                .child(message),
        )
        .into_any_element()
}

fn render_diff_list<V: DiffHost>(
    host: &V,
    ent: Entity<V>,
    chrome: DiffListChrome,
    palette: SagePalette,
    mono: SharedString,
) -> AnyElement {
    let surface = host.diff_surface();
    let min_content_w = surface.prepared.as_ref().map_or(0.0, |p| {
        if p.split {
            p.max_chars as f32 * 14.5 + 160.0
        } else {
            p.max_chars as f32 * 7.4 + 140.0
        }
    });
    let virtual_list = list(surface.list_state.clone(), move |ix, _, cx| {
        render_diff_row(ent.read(cx), &ent, ix, palette, &mono)
    })
    .size_full();
    let viewport_w = surface.viewport_w.clone();
    let visible_right = surface.visible_right.clone();
    let measure_visible_right = canvas(
        move |bounds, window, _| {
            let mask = window.content_mask().bounds;
            visible_right.set((mask.right() - bounds.left()).into());
        },
        |_, _, _, _| {},
    );
    let measure = canvas(
        move |b, window, _| {
            if (viewport_w.replace(b.size.width.into()) - f32::from(b.size.width)).abs() > 0.5 {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    );
    v_flex()
        .group(CHANGE_BUTTONS_GROUP)
        .relative()
        .flex_1()
        .min_h_0()
        .child(crate::mermaid::highlight::axis_locked_hscroll_box(
            chrome.hscroll_id,
            crate::mermaid::highlight::HScrollHeight::Fill,
            chrome.bg,
            0.0,
            None,
            div()
                .min_w(px(min_content_w))
                .w_full()
                .h_full()
                .relative()
                .pb(px(chrome.bottom_pad))
                .child(measure_visible_right.absolute().inset_0())
                .child(virtual_list)
                .into_any_element(),
        ))
        .child(measure.absolute().inset_0())
        .into_any_element()
}

fn render_diff_row<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    virtual_idx: usize,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let surface = host.diff_surface();
    let Some(prepared) = &surface.prepared else {
        return div().into_any_element();
    };
    let anchor = prepared.comment_anchor_index(surface.comment_line);
    if let Some(anchor_idx) = anchor
        && virtual_idx == anchor_idx + 1
    {
        let line_no = surface.comment_line.map_or(1, |(_, ln)| ln);
        return render_inline_comment_box(host, ent, line_no, palette);
    }
    let row_idx = match anchor {
        Some(anchor_idx) if virtual_idx > anchor_idx + 1 => virtual_idx - 1,
        _ => virtual_idx,
    };
    let Some(row) = prepared.rows.get(row_idx) else {
        return div().into_any_element();
    };
    let (row_key, line_no) = match row {
        PreparedDiffRow::Banner { message } => {
            return section_row(message, palette.warning, None, palette);
        }
        PreparedDiffRow::HunkHeader { header } => {
            return section_row(header, palette.accent_text, Some(mono), palette);
        }
        PreparedDiffRow::Fold { first_line, hidden } => {
            return render_fold_row(ent, *first_line, *hidden, palette);
        }
        PreparedDiffRow::Unified {
            row_key, line_no, ..
        }
        | PreparedDiffRow::Split {
            row_key, line_no, ..
        } => (*row_key, *line_no),
    };
    let selected = surface.selected_row == Some(row_idx);
    let commented = surface.comment_line == Some((row_key, line_no));
    let row_grp = SharedString::from(format!("diff-row-grp-{row_idx}"));
    let (id_tag, body): (&'static str, Vec<AnyElement>) = match row {
        PreparedDiffRow::Split { left, right, .. } => (
            "diff-sbs",
            vec![
                render_split_cell(left.as_ref(), true, palette),
                div()
                    .w(px(1.0))
                    .h_full()
                    .bg(palette.hairline)
                    .flex_shrink_0()
                    .into_any_element(),
                render_split_cell(right.as_ref(), false, palette),
            ],
        ),
        _ => ("diff-uni", unified_line_cells(row, true, palette)),
    };
    let bg = unified_row_bg(row, palette);
    let hover = palette.row_hover;
    let e_sel = ent.clone();
    let copy = selected
        .then(|| prepared.row_raw_text(row_idx))
        .flatten()
        .map(|text| copy_line_chip((id_tag, row_idx), text, ent, palette));
    h_flex()
        .id((id_tag, row_idx))
        .group(row_grp.clone())
        .relative()
        .w_full()
        .min_h(px(20.0))
        .items_stretch()
        .font_family(mono.clone())
        .text_xs()
        .line_height(px(20.0))
        .when_some(bg, |this, color| this.bg(color))
        .when(selected, |this| this.bg(palette.row_selected))
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            e_sel.update(cx, |v, cx| {
                v.diff_surface_mut().selected_row = Some(row_idx);
                cx.notify();
            });
        })
        .child(comment_gutter_btn(
            row_key, line_no, commented, row_grp, ent, palette,
        ))
        .children(body)
        .when_some(copy, |row, chip| row.child(chip))
        .children(render_change_mark(host, ent, row_idx, palette))
        .into_any_element()
}

fn section_row(
    text: &SharedString,
    color: Hsla,
    mono: Option<&SharedString>,
    p: SagePalette,
) -> AnyElement {
    div()
        .w_full()
        .px_3()
        .py_1()
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .when_some(mono, |d, font| d.border_t_1().font_family(font.clone()))
        .text_xs()
        .text_color(color)
        .child(text.clone())
        .into_any_element()
}

/// Added / removed background of a unified line row.
pub(crate) fn unified_row_bg(row: &PreparedDiffRow, p: SagePalette) -> Option<Hsla> {
    match row {
        PreparedDiffRow::Unified { kind, .. } => match kind {
            DiffLineKind::Added => Some(p.diff_add_bg),
            DiffLineKind::Removed => Some(p.diff_del_bg),
            DiffLineKind::Context => None,
        },
        _ => None,
    }
}

/// Line-number column(s), `+`/`-` marker, and word-emphasis spans of a unified row; shared by
/// virtual diff rows and Artifact draft rows. `dual_gutter == false` renders the single
/// code-mode line column without a marker.
pub(crate) fn unified_line_cells(
    row: &PreparedDiffRow,
    dual_gutter: bool,
    p: SagePalette,
) -> Vec<AnyElement> {
    let PreparedDiffRow::Unified {
        old_line,
        new_line,
        kind,
        spans,
        ..
    } = row
    else {
        return Vec::new();
    };
    let (marker, marker_color, is_add) = match kind {
        DiffLineKind::Added => ("+", p.success, Some(true)),
        DiffLineKind::Removed => ("-", p.danger, Some(false)),
        DiffLineKind::Context => (" ", p.text_muted, None),
    };
    let mut cells = Vec::with_capacity(4);
    if dual_gutter {
        cells.push(line_num(*old_line, 40.0, false, p).into_any_element());
        cells.push(line_num(*new_line, 40.0, true, p).into_any_element());
        cells.push(
            div()
                .w(px(18.0))
                .text_center()
                .text_color(marker_color)
                .flex_shrink_0()
                .child(marker)
                .into_any_element(),
        );
    } else {
        cells.push(line_num(new_line.or(*old_line), 40.0, true, p).into_any_element());
    }
    cells.push(render_prepared_spans(spans, is_add, p));
    cells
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

fn comment_gutter_btn<V: DiffHost>(
    row_key: usize,
    line_no: u32,
    commented: bool,
    row_grp: SharedString,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    // S-026: keep the comment `+` gutter affordance hover-only unless commented so context and
    // removed lines never look like added lines.
    h_flex()
        .id(("diff-cmt", row_key))
        .debug_selector(move || format!("diff-cmt-{row_key}"))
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
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            ent.update(cx, |v, cx| {
                v.diff_surface_mut().toggle_comment(row_key, line_no);
                cx.notify();
            });
        })
        .child("+")
        .into_any_element()
}

fn copy_line_chip<V: DiffHost>(
    id: (&'static str, usize),
    text: String,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    div()
        .id(SharedString::from(format!("{}-cpy-{}", id.0, id.1)))
        .px_1p5()
        .mr_1()
        .my(px(2.0))
        .rounded(px(4.0))
        .bg(p.fill_soft)
        .text_size(px(10.0))
        .line_height(px(16.0))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .flex_shrink_0()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let state = ent.read(cx).workbench().clone();
            copy_and_toast(&state, text.clone(), "Copied diff line.", cx);
        })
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
