//! Unified & Split diff renderer for Agent Mode right pane (`R01–R04`).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::editor::DiffLine;
use sage_domain::repository::FileChange;

use crate::theme::SagePalette;

use super::diff_actions::render_inline_comment_box;
use super::{AgentRightPane, MAX_DIFF_LINES, notice_row};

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
    let peek_st = pane.state.clone();
    let peek_res = ch.resource.clone();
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
        .child(
            Button::new("rp-peek-file")
                .icon(IconName::Eye)
                .ghost()
                .xsmall()
                .tooltip("Peek read-only file")
                .on_click(move |_, _, cx| {
                    peek_st.update(cx, |s, cx| {
                        s.peek_file_in_right_pane(peek_res.clone(), cx);
                    });
                }),
        );

    let rows = build_diff_rows(pane, expanded, &mono, p, cx);
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(
            v_flex()
                .id("rp-diff-scroll")
                .flex_1()
                .min_h_0()
                .py(px(4.0))
                .when(expanded, |d| d.pb(px(76.0)))
                .overflow_y_scrollbar()
                .children(rows),
        )
        .into_any_element()
}

fn build_diff_rows(
    pane: &AgentRightPane,
    expanded: bool,
    mono: &SharedString,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = Vec::new();
    let diff = match pane.diff_cache.as_ref().map(|(_, r)| r) {
        Some(Ok(d)) if d.binary => {
            rows.push(notice_row("Binary file — inline diff unavailable.", p));
            return rows;
        }
        Some(Ok(d)) if d.hunks.is_empty() => {
            rows.push(notice_row("No working-tree diff hunks for this file.", p));
            return rows;
        }
        Some(Ok(d)) => d,
        Some(Err(err)) => {
            rows.push(notice_row(&format!("Unable to load diff: {err}"), p));
            return rows;
        }
        None => {
            rows.push(notice_row("Loading diff...", p));
            return rows;
        }
    };

    let split = pane.effective_split(expanded);
    let mut k = 0usize;
    for hunk in &diff.hunks {
        if k >= MAX_DIFF_LINES {
            break;
        }
        rows.push(
            div()
                .px(px(12.0))
                .py(px(3.0))
                .bg(p.subcard)
                .font_family(mono.clone())
                .text_size(px(11.0))
                .text_color(p.accent_text)
                .child(hunk.header.clone())
                .into_any_element(),
        );
        if split {
            for (left, right) in build_split_rows(&hunk.lines) {
                if k >= MAX_DIFF_LINES {
                    break;
                }
                let ln = right
                    .and_then(|l| l.new_line)
                    .or_else(|| left.and_then(|l| l.old_line))
                    .unwrap_or(1);
                let commented = pane.comment_line == Some((k, ln));
                rows.push(
                    diff_row_shell(("rp-sbs", k), ln, commented, mono, p, cx)
                        .child(split_cell(left, true, p))
                        .child(div().w(px(1.0)).h_full().bg(p.hairline))
                        .child(split_cell(right, false, p))
                        .into_any_element(),
                );
                if commented {
                    rows.push(render_inline_comment_box(pane, ln, p, cx));
                }
                k += 1;
            }
        } else {
            for line in &hunk.lines {
                if k >= MAX_DIFF_LINES {
                    break;
                }
                let ln = line.new_line.or(line.old_line).unwrap_or(1);
                let commented = pane.comment_line == Some((k, ln));
                let (bg, sign, sfg) = match line.kind.as_str() {
                    "added" => (Some(p.diff_add_bg), "+", p.success),
                    "removed" => (Some(p.diff_del_bg), "-", p.danger),
                    _ => (None, " ", p.text_muted),
                };
                rows.push(
                    diff_row_shell(("rp-uni", k), ln, commented, mono, p, cx)
                        .pr(px(8.0))
                        .when_some(bg, |d, c| d.bg(c))
                        .child(line_num_cell(line.old_line, 30.0, 6.0, p))
                        .child(line_num_cell(line.new_line, 30.0, 6.0, p))
                        .child(
                            div()
                                .w(px(14.0))
                                .flex_shrink_0()
                                .text_color(sfg)
                                .child(sign),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text_body)
                                .child(line.text.clone()),
                        )
                        .into_any_element(),
                );
                if commented {
                    rows.push(render_inline_comment_box(pane, ln, p, cx));
                }
                k += 1;
            }
        }
    }
    rows
}

fn diff_row_shell(
    id: (&'static str, usize),
    line_no: u32,
    commented: bool,
    mono: &SharedString,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let ent = cx.entity();
    let hover = p.row_hover;
    let key_idx = id.1;
    h_flex()
        .id(id)
        .w_full()
        .font_family(mono.clone())
        .text_size(px(11.5))
        .line_height(px(20.0))
        .cursor_pointer()
        .hover(move |h| h.bg(hover))
        .on_click(move |_, _, cx| {
            ent.update(cx, |t, cx| {
                t.comment_line = Some((key_idx, line_no));
                cx.notify();
            });
        })
        .child(
            div()
                .w(px(2.0))
                .h_full()
                .when(commented, |d| d.bg(p.accent)),
        )
}

fn line_num_cell(num: Option<u32>, width: f32, pad_r: f32, p: &SagePalette) -> Div {
    div()
        .w(px(width))
        .pr(px(pad_r))
        .flex_shrink_0()
        .text_right()
        .text_color(p.text_dim)
        .child(num.map_or_else(String::new, |n| n.to_string()))
}

fn split_cell(line: Option<&DiffLine>, is_left: bool, p: &SagePalette) -> AnyElement {
    let Some(line) = line else {
        return div().flex_1().min_w_0().bg(p.subcard).into_any_element();
    };
    let (bg, num) = match (is_left, line.kind.as_str()) {
        (true, "removed") => (Some(p.diff_del_bg), line.old_line),
        (false, "added") => (Some(p.diff_add_bg), line.new_line),
        (true, _) => (None, line.old_line),
        (false, _) => (None, line.new_line),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .when_some(bg, |d, c| d.bg(c))
        .child(line_num_cell(num, 34.0, 8.0, p))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pr(px(6.0))
                .truncate()
                .text_color(p.text_body)
                .child(line.text.clone()),
        )
        .into_any_element()
}

fn build_split_rows(lines: &[DiffLine]) -> Vec<(Option<&DiffLine>, Option<&DiffLine>)> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind == "removed" {
            let r0 = i;
            while i < lines.len() && lines[i].kind == "removed" {
                i += 1;
            }
            let a0 = i;
            while i < lines.len() && lines[i].kind == "added" {
                i += 1;
            }
            let rems = &lines[r0..a0];
            let adds = &lines[a0..i];
            for k in 0..rems.len().max(adds.len()) {
                rows.push((rems.get(k), adds.get(k)));
            }
        } else {
            let is_add = lines[i].kind == "added";
            rows.push(((!is_add).then_some(&lines[i]), Some(&lines[i])));
            i += 1;
        }
    }
    rows
}
