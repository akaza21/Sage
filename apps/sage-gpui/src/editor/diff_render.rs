//! Unified & Split diff row builders for `DiffTabView`.

use gpui::{AnyElement, Context, Div, SharedString, Stateful, div, prelude::*, px};
use gpui_component::h_flex;
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};

use crate::theme::SagePalette;

use super::diff_inline::{render_emphasized_text, render_inline_comment_box};
use super::diff_tab::DiffTabView;

const MAX_DIFF_LINES: usize = 2_000;

struct RowMeta<'a> {
    row_key: usize,
    line_no: u32,
    commented: bool,
    palette: SagePalette,
    mono: &'a SharedString,
}

struct SplitPair<'a> {
    left: Option<&'a DiffLine>,
    right: Option<&'a DiffLine>,
}

pub(super) fn build_diff_rows(
    view: &DiffTabView,
    diff: &FileDiff,
    split_mode: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<DiffTabView>,
) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = Vec::new();
    if diff.truncated {
        rows.push(truncation_banner(
            "Diff output was truncated at the safety limit.",
            palette,
        ));
    }
    let mut k = 0usize;
    let mut hit_cap = false;
    for hunk in &diff.hunks {
        if k >= MAX_DIFF_LINES {
            hit_cap = true;
            break;
        }
        rows.push(render_hunk_header(hunk, palette, mono));
        if split_mode {
            for pair in build_split_rows(&hunk.lines) {
                if k >= MAX_DIFF_LINES {
                    hit_cap = true;
                    break;
                }
                let line_no = pair
                    .right
                    .and_then(|l| l.new_line)
                    .or_else(|| pair.left.and_then(|l| l.old_line))
                    .unwrap_or(1);
                let commented = view.comment_line == Some((k, line_no));
                let meta = RowMeta {
                    row_key: k,
                    line_no,
                    commented,
                    palette,
                    mono,
                };
                rows.push(render_split_row(&meta, pair, cx));
                if commented {
                    rows.push(render_inline_comment_box(view, line_no, palette, cx));
                }
                k += 1;
            }
        } else {
            for (line, peer) in build_unified_pairs(&hunk.lines) {
                if k >= MAX_DIFF_LINES {
                    hit_cap = true;
                    break;
                }
                let line_no = line.new_line.or(line.old_line).unwrap_or(1);
                let commented = view.comment_line == Some((k, line_no));
                let meta = RowMeta {
                    row_key: k,
                    line_no,
                    commented,
                    palette,
                    mono,
                };
                rows.push(render_unified_line(&meta, line, peer, cx));
                if commented {
                    rows.push(render_inline_comment_box(view, line_no, palette, cx));
                }
                k += 1;
            }
        }
    }
    if hit_cap {
        rows.push(truncation_banner(
            "Showing first 2,000 diff lines (display cap reached).",
            palette,
        ));
    }
    rows
}

fn truncation_banner(msg: &'static str, palette: SagePalette) -> AnyElement {
    div()
        .w_full()
        .px_3()
        .py_1()
        .bg(palette.subcard)
        .border_b_1()
        .border_color(palette.hairline)
        .text_xs()
        .text_color(palette.warning)
        .child(msg)
        .into_any_element()
}

fn render_hunk_header(hunk: &DiffHunk, palette: SagePalette, mono: &SharedString) -> AnyElement {
    div()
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
        .child(hunk.header.clone())
        .into_any_element()
}

fn row_shell(
    tag: &'static str,
    meta: &RowMeta<'_>,
    cx: &mut Context<DiffTabView>,
) -> Stateful<Div> {
    let row_key = meta.row_key;
    let line_no = meta.line_no;
    let hover = meta.palette.row_hover;
    h_flex()
        .id((tag, row_key))
        .w_full()
        .font_family(meta.mono.clone())
        .text_xs()
        .line_height(px(19.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_comment_line(row_key, line_no, cx);
        }))
        .child(
            div()
                .w(px(2.0))
                .h_full()
                .flex_shrink_0()
                .when(meta.commented, |d| d.bg(meta.palette.accent)),
        )
}

fn render_unified_line(
    meta: &RowMeta<'_>,
    line: &DiffLine,
    peer: Option<&DiffLine>,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let p = meta.palette;
    let (bg, marker, marker_color, is_add) = match line.kind.as_str() {
        "added" => (Some(p.diff_add_bg), "+", p.success, Some(true)),
        "removed" => (Some(p.diff_del_bg), "-", p.danger, Some(false)),
        _ => (None, " ", p.text_muted, None),
    };
    let peer_str = peer.map(|l| l.text.as_str());
    let text_el = render_emphasized_text(line.text.as_str(), peer_str, is_add, p);

    row_shell("diff-uni", meta, cx)
        .when_some(bg, |this, color| this.bg(color))
        .child(line_num(line.old_line, 40.0, false, p))
        .child(line_num(line.new_line, 40.0, true, p))
        .child(
            div()
                .w(px(18.0))
                .text_center()
                .text_color(marker_color)
                .flex_shrink_0()
                .child(marker),
        )
        .child(text_el)
        .into_any_element()
}

fn render_split_row(
    meta: &RowMeta<'_>,
    pair: SplitPair<'_>,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let p = meta.palette;
    let left_peer = pair
        .right
        .filter(|r| r.kind == "added")
        .map(|r| r.text.as_str());
    let right_peer = pair
        .left
        .filter(|l| l.kind == "removed")
        .map(|l| l.text.as_str());
    row_shell("diff-sbs", meta, cx)
        .child(render_split_cell(pair.left, left_peer, true, p))
        .child(div().w(px(1.0)).bg(p.hairline).flex_shrink_0())
        .child(render_split_cell(pair.right, right_peer, false, p))
        .into_any_element()
}

fn render_split_cell(
    line: Option<&DiffLine>,
    peer_text: Option<&str>,
    is_left: bool,
    palette: SagePalette,
) -> AnyElement {
    let Some(line) = line else {
        return div()
            .flex_1()
            .min_w_0()
            .bg(palette.subcard)
            .into_any_element();
    };
    let (bg, num, is_add) = match (is_left, line.kind.as_str()) {
        (true, "removed") => (Some(palette.diff_del_bg), line.old_line, Some(false)),
        (false, "added") => (Some(palette.diff_add_bg), line.new_line, Some(true)),
        (true, _) => (None, line.old_line, None),
        (false, _) => (None, line.new_line, None),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .when_some(bg, |this, color| this.bg(color))
        .child(line_num(num, 38.0, true, palette))
        .child(render_emphasized_text(
            line.text.as_str(),
            peer_text,
            is_add,
            palette,
        ))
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

fn build_split_rows(lines: &[DiffLine]) -> Vec<SplitPair<'_>> {
    let mut rows = Vec::new();
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].kind == "removed" {
            let rem_start = idx;
            while idx < lines.len() && lines[idx].kind == "removed" {
                idx += 1;
            }
            let add_start = idx;
            while idx < lines.len() && lines[idx].kind == "added" {
                idx += 1;
            }
            let (rems, adds) = (&lines[rem_start..add_start], &lines[add_start..idx]);
            for offset in 0..rems.len().max(adds.len()) {
                rows.push(SplitPair {
                    left: rems.get(offset),
                    right: adds.get(offset),
                });
            }
        } else if lines[idx].kind == "added" {
            rows.push(SplitPair {
                left: None,
                right: Some(&lines[idx]),
            });
            idx += 1;
        } else {
            rows.push(SplitPair {
                left: Some(&lines[idx]),
                right: Some(&lines[idx]),
            });
            idx += 1;
        }
    }
    rows
}

fn build_unified_pairs(lines: &[DiffLine]) -> Vec<(&DiffLine, Option<&DiffLine>)> {
    let mut out = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].kind == "removed" {
            let rem_start = idx;
            while idx < lines.len() && lines[idx].kind == "removed" {
                idx += 1;
            }
            let add_start = idx;
            while idx < lines.len() && lines[idx].kind == "added" {
                idx += 1;
            }
            let (rems, adds) = (&lines[rem_start..add_start], &lines[add_start..idx]);
            for (i, line) in rems.iter().enumerate() {
                out.push((line, adds.get(i)));
            }
            for (i, line) in adds.iter().enumerate() {
                out.push((line, rems.get(i)));
            }
        } else {
            out.push((&lines[idx], None));
            idx += 1;
        }
    }
    out
}
