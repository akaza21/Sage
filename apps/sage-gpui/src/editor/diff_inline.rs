//! Buttons and path line of a Diff tab, and the code line renderer shared by all diffs.

use std::ops::Range;

use gpui::{
    Action, AnyElement, Context, Entity, HighlightStyle, Hsla, SharedString, StyledText, Window,
    combine_highlights, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_git::diff::GitDiffScope;

use crate::file_icons::render_file_icon;
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, ghost_icon_button};

use super::diff_blocks::Undo;
use super::diff_model::DiffLineKind;
use super::diff_surface::DiffHost;
use super::diff_tab::{DIFF_EDITOR_KEY_CONTEXT, DiffTabView, NextChange, PreviousChange};

fn change_totals(view: &DiffTabView) -> (usize, usize, usize) {
    view.surface
        .prepared
        .as_ref()
        .map_or((0, 0, 0), |p| (p.additions, p.deletions, p.changes.len()))
}

/// The buttons of an open Diff tab, shown at the right end of the tab strip.
pub(super) fn render_diff_buttons(view: &DiffTabView, cx: &mut Context<DiffTabView>) -> AnyElement {
    let (.., change_count) = change_totals(view);
    let eid = cx.entity_id();
    let button =
        |tag: &'static str,
         icon: Icon,
         label: &'static str,
         run: fn(&mut DiffTabView, &mut Window, &mut Context<DiffTabView>)| {
            ghost_icon_button((tag, eid), icon, label)
                .small()
                .debug_selector(move || tag.into())
                .size(px(22.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    run(this, window, cx);
                }))
        };
    let step = |button: Button, label: &'static str, action: &dyn Action| {
        button
            .tooltip_with_action(label, action, Some(DIFF_EDITOR_KEY_CONTEXT))
            .disabled(change_count == 0)
    };
    let previous = button(
        "diff-previous-change",
        Icon::new(IconName::ArrowUp),
        "Previous Change",
        |this, _, cx| this.step_change(false, cx),
    );
    let next = button(
        "diff-next-change",
        Icon::new(IconName::ArrowDown),
        "Next Change",
        |this, _, cx| this.step_change(true, cx),
    );
    let stage = button(
        "diff-stage",
        Icon::new(IconName::Plus),
        "Stage Changes",
        |this, _, cx| this.mutate_git(true, cx),
    );
    let unstage = button(
        "diff-unstage",
        Icon::new(IconName::Minus),
        "Unstage Changes",
        |this, _, cx| this.mutate_git(false, cx),
    );
    let discard = button(
        "diff-discard",
        Icon::new(AssetIcon::Undo2),
        "Discard Changes",
        |this, window, cx| this.ask_to_undo(Undo::File, window, cx),
    );
    let side_by_side = button(
        "diff-side-by-side",
        Icon::new(AssetIcon::Columns2),
        if view.split_mode {
            "Show Changes Inline"
        } else {
            "Show Changes Side by Side"
        },
        |this, _, cx| this.toggle_side_by_side(cx),
    );
    let open_file = button(
        "diff-open-file",
        Icon::new(IconName::FileText),
        "Open File",
        |this, _, cx| this.open_file(cx),
    );

    h_flex()
        .flex_shrink_0()
        .px(px(8.0))
        .gap(px(2.0))
        .child(step(previous, "Previous Change", &PreviousChange))
        .child(step(next, "Next Change", &NextChange))
        .when(view.scope != Some(GitDiffScope::Staged), |row| {
            row.child(stage.disabled(view.busy))
        })
        .when(view.scope != Some(GitDiffScope::Unstaged), |row| {
            row.child(unstage.disabled(view.busy))
        })
        .when(view.scope != Some(GitDiffScope::Staged), |row| {
            row.child(discard.disabled(view.busy || !view.file_can_be_discarded))
        })
        .child(side_by_side.selected(view.split_mode))
        .child(open_file)
        .into_any_element()
}

/// The line under the tab strip: the file's path, its counts, and which changes are shown.
pub(super) fn render_diff_path_line(
    view: &DiffTabView,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (additions, deletions, _) = change_totals(view);
    let eid = cx.entity_id();
    let scope_button = |tag: &'static str, label: &'static str, scope: Option<GitDiffScope>| {
        Button::new((tag, eid))
            .debug_selector(move || tag.into())
            .xsmall()
            .ghost()
            .selected(view.scope == scope)
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope, cx)))
    };
    let path = view
        .state
        .read(cx)
        .disambiguated_resource_path(&view.resource);
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let folders = folders.split('/').filter(|folder| !folder.is_empty());

    h_flex()
        .h(px(24.0))
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .justify_between()
        .gap_2()
        .bg(palette.card)
        .text_xs()
        .text_color(palette.text_muted)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_1()
                .children(folders.map(|folder| {
                    h_flex()
                        .gap_1()
                        .min_w_0()
                        .child(div().truncate().child(folder.to_owned()))
                        .child(Icon::new(IconName::ChevronRight).size(px(12.0)))
                }))
                .child(render_file_icon(name, 13.0, &palette))
                .child(div().truncate().child(name.to_owned()))
                .child(stat_pill(
                    format!("+{additions}"),
                    palette.diff_add_bg,
                    palette.success,
                ))
                .child(stat_pill(
                    format!("-{deletions}"),
                    palette.diff_del_bg,
                    palette.danger,
                )),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(scope_button("diff-sc-all", "All", None))
                .child(scope_button(
                    "diff-sc-stg",
                    "Staged",
                    Some(GitDiffScope::Staged),
                ))
                .child(scope_button(
                    "diff-sc-uns",
                    "Unstaged",
                    Some(GitDiffScope::Unstaged),
                ))
                .child(
                    ghost_icon_button(("diff-refresh", eid), IconName::RefreshCw, "Refresh diff")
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

/// Renders one line of code with its word emphasis and colors, without `.truncate()`, allowing
/// full horizontal scroll.
pub(crate) fn render_prepared_spans(
    text: &SharedString,
    spans: &[(bool, SharedString)],
    colors: &[(Range<usize>, HighlightStyle)],
    is_add: Option<bool>,
    palette: SagePalette,
) -> AnyElement {
    let emphasis = HighlightStyle {
        background_color: Some(match is_add {
            Some(true) => emphasis_bg(palette.success),
            Some(false) => emphasis_bg(palette.danger),
            None => palette.fill_soft,
        }),
        ..Default::default()
    };
    let mut end = 0;
    let emphasized = spans.iter().filter_map(|(emphasized, part)| {
        let start = end;
        end += part.len();
        emphasized.then_some((start..end, emphasis))
    });
    div()
        .flex_1()
        .min_w_0()
        .px_2()
        .whitespace_nowrap()
        .text_color(palette.text_body)
        .child(
            StyledText::new(text.clone())
                .with_highlights(combine_highlights(emphasized, colors.iter().cloned())),
        )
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

pub(super) fn change_sign(kind: DiffLineKind, palette: SagePalette) -> AnyElement {
    let (sign, color) = match kind {
        DiffLineKind::Added => ("+", palette.success),
        DiffLineKind::Removed => ("-", palette.danger),
        DiffLineKind::Context => ("", palette.text_muted),
    };
    div()
        .w(px(24.0))
        .text_center()
        .text_color(color)
        .flex_shrink_0()
        .child(sign)
        .into_any_element()
}
