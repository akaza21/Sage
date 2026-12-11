//! Diff toolbar, word-level emphasis (`similar::TextDiff::from_words`),
//! inline line comment box, and notices for `DiffTabView`.

use gpui::{AnyElement, Context, FontWeight, Hsla, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::editor::FileDiff;
use similar::{ChangeTag, TextDiff};

use crate::theme::SagePalette;

use super::diff_tab::DiffTabView;

const MAX_WORD_DIFF_BYTES: usize = 512;

pub(super) fn render_diff_toolbar(
    view: &DiffTabView,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (adds, dels) = view.diff.as_ref().map_or((0, 0), count_diff_stats);
    let eid = cx.entity_id();
    let unified_btn = Button::new(("diff-unified", eid))
        .xsmall()
        .label("Unified")
        .on_click(cx.listener(|this, _, _, cx| {
            this.split_mode = false;
            cx.notify();
        }));
    let split_btn = Button::new(("diff-split", eid))
        .xsmall()
        .label("Split")
        .on_click(cx.listener(|this, _, _, cx| {
            this.split_mode = true;
            cx.notify();
        }));

    h_flex()
        .h(px(36.0))
        .w_full()
        .px_3()
        .justify_between()
        .gap_2()
        .bg(palette.card)
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(view.resource.relative_path.clone()),
                )
                .child(stat_pill(
                    format!("+{adds}"),
                    palette.diff_add_bg,
                    palette.success,
                ))
                .child(stat_pill(
                    format!("-{dels}"),
                    palette.diff_del_bg,
                    palette.danger,
                )),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(if !view.split_mode {
                    unified_btn.secondary()
                } else {
                    unified_btn.ghost()
                })
                .child(if view.split_mode {
                    split_btn.secondary()
                } else {
                    split_btn.ghost()
                })
                .child(
                    Button::new(("diff-stage", eid))
                        .xsmall()
                        .ghost()
                        .disabled(view.busy)
                        .icon(IconName::Plus)
                        .label("Stage")
                        .on_click(cx.listener(|this, _, _, cx| this.mutate_git(true, cx))),
                )
                .child(
                    Button::new(("diff-unstage", eid))
                        .xsmall()
                        .ghost()
                        .disabled(view.busy)
                        .icon(IconName::Minus)
                        .label("Unstage")
                        .on_click(cx.listener(|this, _, _, cx| this.mutate_git(false, cx))),
                )
                .child(
                    Button::new(("diff-open-file", eid))
                        .xsmall()
                        .ghost()
                        .icon(IconName::FileText)
                        .label("Open File")
                        .on_click(cx.listener(|this, _, _, cx| this.open_file(cx))),
                )
                .child(
                    Button::new(("diff-refresh", eid))
                        .xsmall()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip("Refresh diff")
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                ),
        )
        .into_any_element()
}

pub(super) fn stat_pill(label: String, bg: Hsla, fg: Hsla) -> AnyElement {
    div()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(bg)
        .text_xs()
        .text_color(fg)
        .flex_shrink_0()
        .child(label)
        .into_any_element()
}

pub(super) fn count_diff_stats(diff: &FileDiff) -> (usize, usize) {
    diff.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .fold((0, 0), |(a, d), line| match line.kind.as_str() {
            "added" => (a + 1, d),
            "removed" => (a, d + 1),
            _ => (a, d),
        })
}

pub(super) fn empty_notice(message: String, palette: SagePalette, is_error: bool) -> AnyElement {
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

pub(super) fn render_emphasized_text(
    text: &str,
    peer: Option<&str>,
    is_add: Option<bool>,
    palette: SagePalette,
) -> AnyElement {
    let (Some(peer_text), Some(added)) = (peer, is_add) else {
        return plain_code_cell(text, palette);
    };
    if text.len() > MAX_WORD_DIFF_BYTES || peer_text.len() > MAX_WORD_DIFF_BYTES {
        return plain_code_cell(text, palette);
    }
    let (old, new, target_tag, emph_bg) = if added {
        (
            peer_text,
            text,
            ChangeTag::Insert,
            emphasis_bg(palette.success),
        )
    } else {
        (
            text,
            peer_text,
            ChangeTag::Delete,
            emphasis_bg(palette.danger),
        )
    };
    let diff = TextDiff::from_words(old, new);
    let mut spans: Vec<(bool, String)> = Vec::new();
    for change in diff.iter_all_changes() {
        let tag = change.tag();
        if (added && tag == ChangeTag::Delete) || (!added && tag == ChangeTag::Insert) {
            continue;
        }
        let emphasized = tag == target_tag;
        if let Some((last_emph, last_text)) = spans.last_mut()
            && *last_emph == emphasized
        {
            last_text.push_str(change.value());
        } else {
            spans.push((emphasized, change.value().to_owned()));
        }
    }
    if spans.is_empty() || spans.len() > 64 {
        return plain_code_cell(text, palette);
    }
    h_flex()
        .flex_1()
        .min_w_0()
        .px_2()
        .overflow_hidden()
        .children(spans.into_iter().map(|(emph, seg)| {
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_color(palette.text_primary)
                .when(emph, |d| d.rounded(px(3.0)).bg(emph_bg))
                .child(seg)
        }))
        .into_any_element()
}

fn plain_code_cell(text: &str, palette: SagePalette) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .px_2()
        .text_color(palette.text_body)
        .whitespace_nowrap()
        .truncate()
        .child(text.to_owned())
        .into_any_element()
}

fn emphasis_bg(base: Hsla) -> Hsla {
    Hsla {
        h: base.h,
        s: base.s,
        l: base.l,
        a: 0.28,
    }
}

pub(super) fn render_inline_comment_box(
    view: &DiffTabView,
    line_no: u32,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    v_flex()
        .mx(px(12.0))
        .my(px(6.0))
        .ml(px(44.0))
        .rounded(px(10.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.accent)
        .child(
            div()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .child(Input::new(&view.comment_input).small().appearance(false)),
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
                        .text_color(palette.text_muted)
                        .child(format!("Attaches to review chat with line {line_no}")),
                )
                .child(
                    div()
                        .id(("diff-comment-cancel", eid))
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_comment(cx)))
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id(("diff-comment-submit", eid))
                        .h(px(26.0))
                        .px(px(12.0))
                        .rounded(px(7.0))
                        .bg(palette.accent)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_inverse)
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.submit_inline_comment(win, cx);
                        }))
                        .child("Comment"),
                ),
        )
        .into_any_element()
}
