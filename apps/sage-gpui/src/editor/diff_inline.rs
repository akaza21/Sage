//! Diff toolbar (with `All | Staged | Unstaged` scope toggle), precomputed span renderer, and
//! notices for `DiffTabView`.

use gpui::{Action, AnyElement, Context, Entity, Hsla, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex};
use sage_git::diff::GitDiffScope;

use crate::theme::SagePalette;

use super::diff_surface::DiffHost;
use super::diff_tab::{DIFF_EDITOR_KEY_CONTEXT, DiffTabView, NextChange, PreviousChange};
use crate::ui::{Labeled as _, copy_and_toast, ghost_icon_button};

pub(super) fn render_diff_toolbar(
    view: &DiffTabView,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (adds, dels) = view
        .surface
        .prepared
        .as_ref()
        .map_or((0, 0), |p| (p.additions, p.deletions));
    let change_count = view
        .surface
        .prepared
        .as_ref()
        .map_or(0, |p| p.changes.len());
    let eid = cx.entity_id();
    let scope_btn = |tag: &'static str, lbl: &'static str, target: Option<GitDiffScope>| {
        let active = view.scope == target;
        let btn = Button::new((tag, eid))
            .debug_selector(move || tag.into())
            .xsmall()
            .label(lbl)
            .on_click(cx.listener(move |this, _, _, cx| this.set_scope(target, cx)));
        if active { btn.secondary() } else { btn.ghost() }
    };
    let mode_btn = |tag: &'static str, lbl: &'static str, split: bool| {
        let btn = Button::new((tag, eid))
            .xsmall()
            .label(lbl)
            .on_click(cx.listener(move |this, _, _, cx| this.set_split_mode(split, cx)));
        if view.split_mode == split {
            btn.secondary()
        } else {
            btn.ghost()
        }
    };
    let step_btn = |tag: &'static str, icon: IconName, label: &'static str, forward: bool| {
        let action: Box<dyn Action> = if forward {
            Box::new(NextChange)
        } else {
            Box::new(PreviousChange)
        };
        ghost_icon_button((tag, eid), icon, label)
            .tooltip_with_action(label, action.as_ref(), Some(DIFF_EDITOR_KEY_CONTEXT))
            .debug_selector(move || tag.into())
            .disabled(change_count == 0)
            .on_click(cx.listener(move |this, _, _, cx| this.step_change(forward, cx)))
    };
    let git_btn = |tag: &'static str, lbl: &'static str, tip: &'static str, stage: bool| {
        Button::new((tag, eid))
            .xsmall()
            .ghost()
            .disabled(view.busy)
            .tooltip(if view.busy {
                "Updating git status…"
            } else {
                tip
            })
            .icon(if stage {
                IconName::Plus
            } else {
                IconName::Minus
            })
            .label(lbl)
            .on_click(cx.listener(move |this, _, _, cx| this.mutate_git(stage, cx)))
    };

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
                .overflow_hidden()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(
                            view.state
                                .read(cx)
                                .disambiguated_resource_path(&view.resource),
                        ),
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
                .child(step_btn(
                    "diff-previous-change",
                    IconName::ArrowUp,
                    "Previous Change",
                    false,
                ))
                .child(step_btn(
                    "diff-next-change",
                    IconName::ArrowDown,
                    "Next Change",
                    true,
                ))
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
                .child(mode_btn("diff-unified", "Unified", false))
                .child(mode_btn("diff-split", "Split", true))
                .child(git_btn("diff-stage", "Stage", "Stage file", true))
                .child(git_btn("diff-unstage", "Unstage", "Unstage file", false))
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
    Hsla { a: 0.28, ..base }
}

pub(super) fn copy_line_chip<V: DiffHost>(
    id: (&'static str, usize),
    text: String,
    right: f32,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    div()
        .id(SharedString::from(format!("{}-cpy-{}", id.0, id.1)))
        .px_1p5()
        .mr(px(right))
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
