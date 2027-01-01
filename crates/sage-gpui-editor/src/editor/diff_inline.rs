//! Buttons and path line of a Diff tab.

use gpui::{Action, AnyElement, App, Context, Hsla, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_git::diff::GitDiffScope;

use sage_gpui_core::shell_shared::keybindings::{keys_of, with_keys};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::ghost_icon_button;

use super::code_tab_bar::file_basename;
use super::diff_tab::{DiffTabView, NextChange, PreviousChange};
use super::review_bar::{SHRINKS_FIRST, words};

const NAME_CHAR_WIDTH: f32 = 7.0;
const NAME_EDGES: f32 = 64.0;
const FOLDERS_SHRINK: f32 = 1e4;

fn change_totals(view: &DiffTabView) -> (usize, usize, usize) {
    view.surface
        .prepared
        .as_ref()
        .map_or((0, 0, 0), |p| (p.additions, p.deletions, p.changes.len()))
}

pub(super) struct DiffCommand {
    tag: &'static str,
    icon: Icon,
    pub(super) label: &'static str,
    action: Option<&'static dyn Action>,
    pub(super) is_enabled: bool,
    is_for_reading: bool,
    run: fn(&mut DiffTabView, &mut Window, &mut Context<DiffTabView>),
}

impl DiffCommand {
    pub(super) fn keys(&self, cx: &App) -> String {
        self.action.map_or_else(String::new, |it| keys_of(it, cx))
    }

    fn tooltip(&self, cx: &App) -> SharedString {
        let label = self.label;
        self.action
            .map_or_else(|| label.into(), |action| with_keys(label, action, cx))
    }

    pub(super) fn run(
        &self,
        view: &mut DiffTabView,
        window: &mut Window,
        cx: &mut Context<DiffTabView>,
    ) {
        view.focus.focus(window, cx);
        (self.run)(view, window, cx);
    }
}

/// What the strip and the More menu offer for an open Diff tab.
pub(super) fn diff_commands(view: &DiffTabView) -> Vec<DiffCommand> {
    let (.., change_count) = change_totals(view);
    let shows_git = !view.shows_saved_edits;
    let shows_unstaged = shows_git && matches!(view.scope, None | Some(GitDiffScope::Unstaged));
    let shows_staged = shows_git && matches!(view.scope, None | Some(GitDiffScope::Staged));
    let command = |tag, icon: Icon, label, run| DiffCommand {
        tag,
        icon,
        label,
        action: None,
        is_enabled: true,
        is_for_reading: false,
        run,
    };
    let step = |tag, icon, label, action: &'static dyn Action, run| DiffCommand {
        action: Some(action),
        is_enabled: change_count > 0,
        is_for_reading: true,
        ..command(tag, Icon::new(icon), label, run)
    };
    let git = |tag, icon, label, run| DiffCommand {
        is_enabled: !view.busy,
        ..command(tag, icon, label, run)
    };
    let previous = step(
        "diff-previous-change",
        IconName::ArrowUp,
        "Previous Change",
        &PreviousChange,
        |this, _, cx| this.step_change(false, cx),
    );
    let next = step(
        "diff-next-change",
        IconName::ArrowDown,
        "Next Change",
        &NextChange,
        |this, _, cx| this.step_change(true, cx),
    );
    let (plus, minus) = (Icon::new(IconName::Plus), Icon::new(IconName::Minus));
    let stage = git("diff-stage", plus, "Stage Changes", |this, _, cx| {
        this.mutate_git(true, cx);
    });
    let unstage = git("diff-unstage", minus, "Unstage Changes", |this, _, cx| {
        this.mutate_git(false, cx);
    });
    let discard = git(
        "diff-discard",
        Icon::new(AssetIcon::Undo2),
        "Discard Changes",
        |this, window, cx| this.ask_to_discard_file(window, cx),
    );
    let layout = if view.split_mode {
        "Show Changes Inline"
    } else {
        "Show Changes Side by Side"
    };
    let side_by_side = command(
        "diff-side-by-side",
        Icon::new(AssetIcon::Columns2),
        layout,
        |this, _, cx| this.toggle_side_by_side(cx),
    );
    let open_file = command(
        "diff-open-file",
        Icon::new(IconName::FileText),
        "Open File",
        |this, _, cx| this.open_file(cx),
    );
    let commands = [
        Some(previous),
        Some(next),
        shows_unstaged.then_some(stage),
        shows_staged.then_some(unstage),
        shows_unstaged.then_some(DiffCommand {
            is_enabled: !view.busy && view.file_can_be_discarded,
            ..discard
        }),
        (!view.shares_window).then_some(DiffCommand {
            is_for_reading: true,
            ..side_by_side
        }),
        Some(open_file),
    ];
    commands.into_iter().flatten().collect()
}

/// The buttons of an open Diff tab in the tab strip. Those that don't fit wrap out of sight.
pub(super) fn render_diff_buttons(view: &DiffTabView, cx: &mut Context<DiffTabView>) -> AnyElement {
    let eid = cx.entity_id();
    let split_mode = view.split_mode;
    let is_review = view.is_review();
    let commands = diff_commands(view).into_iter();
    let shown = commands.filter(move |command| !is_review || command.is_for_reading);
    let buttons = shown.map(|command| {
        let tag = command.tag;
        ghost_icon_button((tag, eid), command.icon.clone(), command.tooltip(cx))
            .small()
            .debug_selector(move || tag.into())
            .with_size(px(20.0))
            .size(px(22.0))
            .disabled(!command.is_enabled)
            .selected(split_mode && tag == "diff-side-by-side")
            .on_click(cx.listener(move |this, _, window, cx| command.run(this, window, cx)))
    });
    h_flex()
        .h(px(22.0))
        .min_w_0()
        .flex_wrap()
        .overflow_hidden()
        .gap_x(px(2.0))
        .gap_y(px(8.0))
        .children(buttons)
        .into_any_element()
}

/// The line under the tab strip: the file's path, its counts, and which changes are shown.
pub(super) fn render_diff_path_line(
    view: &DiffTabView,
    palette: SagePalette,
    cx: &mut Context<DiffTabView>,
) -> AnyElement {
    let (additions, deletions, _) = change_totals(view);
    let (added, removed) = (format!("+{additions}"), format!("-{deletions}"));
    let eid = cx.entity_id();
    let scope_button = |tag: &'static str, label: &'static str, scope: Option<GitDiffScope>| {
        Button::new((tag, eid))
            .debug_selector(move || tag.into())
            .xsmall()
            .ghost()
            .selected(view.scope == scope)
            .toggled(view.scope == scope)
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope.clone(), cx)))
    };

    let is_review = view.is_review();
    let name_chars = file_basename(&view.resource.relative_path).chars().count();
    let mut path = div()
        .min_w(ui_px(name_chars as f32 * NAME_CHAR_WIDTH) + px(NAME_EDGES))
        .overflow_hidden()
        .child(view.path_bar.clone());
    path.style().flex_shrink = Some(FOLDERS_SHRINK);
    h_flex()
        .h(px(if is_review { 32.0 } else { 24.0 }))
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .gap_1()
        .bg(palette.card)
        .text_xs()
        .text_color(palette.text_muted)
        .child(path)
        .child(
            words(SHRINKS_FIRST)
                .child(stat_pill(added, palette.diff_add_bg, palette.success))
                .child(stat_pill(removed, palette.diff_del_bg, palette.danger)),
        )
        .child(div().flex_1())
        .child(
            words(1.0)
                .when(view.shows_git_changes(), |line| {
                    let staged = Some(GitDiffScope::Staged);
                    let unstaged = Some(GitDiffScope::Unstaged);
                    line.child(scope_button("diff-sc-all", "All", None))
                        .child(scope_button("diff-sc-stg", "Staged", staged))
                        .child(scope_button("diff-sc-uns", "Unstaged", unstaged))
                })
                .child(
                    ghost_icon_button(("diff-refresh", eid), IconName::RefreshCw, "Refresh diff")
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .when(is_review, |line| {
                    line.child(
                        Button::new(("review-open-file", eid))
                            .debug_selector(|| "review-open-file".into())
                            .ghost()
                            .xsmall()
                            .text_color(palette.accent_text)
                            .icon(IconName::FileText)
                            .label("Open File")
                            .on_click(cx.listener(|this, _, _, cx| this.open_file(cx))),
                    )
                }),
        )
        .into_any_element()
}

fn stat_pill(label: String, bg: Hsla, fg: Hsla) -> AnyElement {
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
