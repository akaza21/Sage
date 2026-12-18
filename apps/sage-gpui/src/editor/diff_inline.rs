//! Diff toolbar (with `All | Staged | Unstaged` scope toggle), precomputed span renderer,
//! inline line comment box, and notices for `DiffTabView`.

use gpui::{AnyElement, Context, FontWeight, Hsla, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use sage_git::diff::GitDiffScope;

use crate::theme::SagePalette;

use super::diff_tab::DiffTabView;
use crate::ui::Labeled as _;

pub(super) fn render_diff_toolbar(
    view: &DiffTabView,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (adds, dels) = view
        .prepared
        .as_ref()
        .map_or((0, 0), |p| (p.additions, p.deletions));
    let eid = cx.entity_id();
    let scope_btn = |tag: &'static str, lbl: &'static str, target: Option<GitDiffScope>| {
        let active = super::diff_tab::same_diff_scope(view.scope, target);
        let btn = Button::new((tag, eid))
            .xsmall()
            .label(lbl)
            .on_click(cx.listener(move |this, _, _, cx| this.set_scope(target, cx)));
        if active { btn.secondary() } else { btn.ghost() }
    };
    let unified_btn = Button::new(("diff-unified", eid))
        .xsmall()
        .label("Unified")
        .on_click(cx.listener(|this, _, _, cx| this.set_split_mode(false, cx)));
    let split_btn = Button::new(("diff-split", eid))
        .xsmall()
        .label("Split")
        .on_click(cx.listener(|this, _, _, cx| this.set_split_mode(true, cx)));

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
                .child(scope_btn("diff-sc-all", "All", None))
                .child(scope_btn(
                    "diff-sc-stg",
                    "Staged",
                    Some(GitDiffScope::Staged),
                ))
                .child(scope_btn(
                    "diff-sc-uns",
                    "Unstaged",
                    Some(GitDiffScope::Unstaged),
                ))
                .child(div().w(px(1.0)).h(px(14.0)).bg(palette.hairline))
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
                        .tooltip(if view.busy {
                            "Updating git status…"
                        } else {
                            "Stage file"
                        })
                        .icon(IconName::Plus)
                        .label("Stage")
                        .on_click(cx.listener(|this, _, _, cx| this.mutate_git(true, cx))),
                )
                .child(
                    Button::new(("diff-unstage", eid))
                        .xsmall()
                        .ghost()
                        .disabled(view.busy)
                        .tooltip(if view.busy {
                            "Updating git status…"
                        } else {
                            "Unstage file"
                        })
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
                        .labeled("Refresh diff")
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

/// Renders precomputed word-diff spans without `.truncate()`, allowing full horizontal scroll.
pub(crate) fn render_prepared_spans(
    spans: &[(bool, SharedString)],
    is_add: Option<bool>,
    palette: SagePalette,
) -> AnyElement {
    let emph_bg = match is_add {
        Some(true) => emphasis_bg(palette.success),
        Some(false) => emphasis_bg(palette.danger),
        None => palette.fill_soft,
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .px_2()
        .children(spans.iter().map(|(emph, seg)| {
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_color(if *emph {
                    palette.text_primary
                } else {
                    palette.text_body
                })
                .when(*emph, |d| d.rounded(px(3.0)).bg(emph_bg))
                .child(seg.clone())
        }))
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
