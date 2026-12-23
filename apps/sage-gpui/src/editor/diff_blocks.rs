//! The parts of a diff that act on one change: the row that opens folded lines, the mark beside
//! the current change, and the buttons that stage, unstage or undo it.

use gpui::{AnyElement, Context, Entity, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use sage_domain::editor::{DiffLine, FileDiff};
use sage_git::blocks::BlockAction;
use sage_git::diff::GitDiffScope;

use crate::agent::render_calm_banner_strip;
use crate::theme::SagePalette;
use crate::ui::{first_click, ghost_icon_button, toast};
use gpui_kit_assets::IconName as AssetIcon;

use super::diff_surface::DiffHost;
use super::diff_tab::DiffTabView;

const CHANGE_BUTTON_PX: f32 = 22.0;
const CHANGE_BUTTONS_RIGHT_PX: f32 = 10.0;
pub(super) const CHANGE_BUTTONS_SPACE_PX: f32 = 64.0;
pub(super) const CHANGE_BUTTONS_GROUP: &str = "diff-change-buttons";

pub(super) enum Undo {
    Change(Vec<DiffLine>),
    File(FileDiff, Option<GitDiffScope>),
}

fn action_label(action: BlockAction) -> &'static str {
    match action {
        BlockAction::Stage => "Stage Block",
        BlockAction::Unstage => "Unstage Block",
        BlockAction::Undo => "Revert Block",
    }
}

pub(super) fn render_fold_row<V: DiffHost>(
    ent: &Entity<V>,
    first_line: u32,
    hidden: usize,
    palette: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    let label = SharedString::from(format!("{hidden} hidden lines"));
    h_flex()
        .id(("diff-fold", first_line))
        .debug_selector(move || format!("diff-fold-{first_line}"))
        .role(gpui::Role::Button)
        .aria_label(format!("Show {hidden} hidden lines"))
        .tab_index(0)
        .w_full()
        .h(px(24.0))
        .my(px(2.0))
        .pl(px(30.0))
        .gap(px(8.0))
        .border_1()
        .border_color(palette.surface_elevated)
        .bg(palette.surface_elevated)
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .cursor_pointer()
        .hover(move |row| row.text_color(palette.text_primary))
        .focus_visible(move |row| row.border_color(palette.accent))
        .on_click(move |_, window, cx| {
            ent.update(cx, |view, cx| view.open_fold(first_line, window, cx));
        })
        .child(Icon::new(AssetIcon::UnfoldVertical).size(px(12.0)))
        .child(label)
        .into_any_element()
}

pub(super) fn render_change_mark<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    row_idx: usize,
    palette: SagePalette,
) -> Vec<AnyElement> {
    let surface = host.diff_surface();
    let Some(changes) = surface.prepared.as_ref().map(|p| &p.changes) else {
        return Vec::new();
    };
    let change_ix = changes.partition_point(|change| change.rows.end <= row_idx);
    let Some(change) = changes.get(change_ix).filter(|c| c.rows.contains(&row_idx)) else {
        return Vec::new();
    };
    let is_current = surface.current_change == Some(change_ix);
    let mut parts = Vec::new();
    if is_current {
        parts.push(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(palette.accent)
                .into_any_element(),
        );
    }
    if change.rows.start == row_idx
        && let Some(buttons) = host.change_buttons(change_ix, ent, palette)
    {
        parts.push(buttons);
    }
    parts
}

impl DiffTabView {
    pub(super) const fn shows_git_changes(&self) -> bool {
        !matches!(
            self.scope,
            Some(GitDiffScope::Commit(_) | GitDiffScope::SinceBase { .. } | GitDiffScope::File(_))
        )
    }

    fn change_actions(&self) -> &'static [BlockAction] {
        match self.scope {
            _ if !self.changes_can_be_used_alone => &[],
            Some(GitDiffScope::Staged) => &[BlockAction::Unstage],
            Some(
                GitDiffScope::Commit(_) | GitDiffScope::SinceBase { .. } | GitDiffScope::File(_),
            ) => &[],
            Some(GitDiffScope::Unstaged) | None => &[BlockAction::Undo, BlockAction::Stage],
        }
    }

    pub(super) fn render_change_buttons(
        &self,
        change: usize,
        ent: &Entity<Self>,
        palette: SagePalette,
    ) -> Option<AnyElement> {
        let actions = self.change_actions();
        let shown = self.surface.prepared.as_ref()?.changes.get(change)?;
        if actions.is_empty() || !shown.fully_shown {
            return None;
        }
        let width = CHANGE_BUTTON_PX * actions.len() as f32 + 2.0;
        let left = self.surface.visible_right.get() - CHANGE_BUTTONS_RIGHT_PX - width;
        let is_current = self.surface.current_change == Some(change);
        Some(
            h_flex()
                .absolute()
                .top_0()
                .left(px(left.max(0.0)))
                .w(px(width))
                .h(px(20.0))
                .justify_center()
                .rounded(px(5.0))
                .border_1()
                .border_color(palette.hairline_strong)
                .bg(palette.surface_elevated)
                .when(!is_current, |buttons| {
                    buttons
                        .opacity(0.0)
                        .group_hover(CHANGE_BUTTONS_GROUP, |buttons| buttons.opacity(1.0))
                })
                .children(actions.iter().map(|&action| {
                    let ent = ent.clone();
                    let label = action_label(action);
                    ghost_icon_button(
                        SharedString::from(format!("{label}-{change}")),
                        match action {
                            BlockAction::Stage => Icon::new(IconName::Plus),
                            BlockAction::Unstage => Icon::new(IconName::Minus),
                            BlockAction::Undo => Icon::new(AssetIcon::Undo2),
                        },
                        label,
                    )
                    .debug_selector(move || format!("{label}-{change}"))
                    .size(px(18.0))
                    .tab_stop(is_current)
                    .disabled(self.busy)
                    .on_click(first_click(move |_, window, cx| {
                        cx.stop_propagation();
                        ent.update(cx, |view, cx| {
                            view.focus.focus(window, cx);
                            view.request_change(change, action, window, cx);
                        });
                    }))
                }))
                .into_any_element(),
        )
    }

    fn request_change(
        &mut self,
        change: usize,
        action: BlockAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.surface.current_change = Some(change);
        let Some(lines) = self.change_lines(change) else {
            return;
        };
        if action != BlockAction::Undo {
            self.use_change(lines, action, cx);
            return;
        }
        self.ask_to_undo(Undo::Change(lines), window, cx);
    }

    pub(super) fn ask_to_undo(&mut self, undo: Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_unsaved_edits(cx) {
            return;
        }
        self.confirm_undo = Some(undo);
        self.question_focus.focus(window, cx);
        cx.notify();
    }

    fn refuse_unsaved_edits(&self, cx: &mut Context<Self>) -> bool {
        let unsaved = self
            .state
            .read(cx)
            .has_dirty_editor_tab(&self.project_id, &self.resource);
        if unsaved {
            toast(
                &self.state,
                "This file has unsaved edits in a tab. Save or discard them first.",
                true,
                cx,
            );
        }
        unsaved
    }

    fn change_lines(&self, change: usize) -> Option<Vec<DiffLine>> {
        let change = self.surface.prepared.as_ref()?.changes.get(change)?;
        let hunk = self.diff.as_ref()?.as_ref().ok()?.hunks.get(change.hunk)?;
        hunk.lines.get(change.lines.clone()).map(<[_]>::to_vec)
    }

    fn use_change(&mut self, lines: Vec<DiffLine>, action: BlockAction, cx: &mut Context<Self>) {
        let done = match action {
            BlockAction::Stage => "Staged one change in",
            BlockAction::Unstage => "Unstaged one change in",
            BlockAction::Undo => "Undid one change in",
        };
        let (project_id, resource) = (self.project_id.clone(), self.resource.clone());
        self.run_git(done, cx, move |runtime| {
            runtime.git_change_block(&project_id, &resource, lines, action)
        });
    }

    pub(super) fn ask_to_discard_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Ok(shown)) = &self.diff {
            self.ask_to_undo(Undo::File(shown.clone(), self.scope.clone()), window, cx);
        }
    }

    fn discard_file(
        &mut self,
        shown: FileDiff,
        scope: Option<GitDiffScope>,
        cx: &mut Context<Self>,
    ) {
        let project_id = self.project_id.clone();
        self.run_git("Discarded changes in", cx, move |runtime| {
            runtime.git_discard_shown_file(&project_id, &shown, scope)
        });
    }

    pub(super) fn render_undo_question(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (question, answer) = match self.confirm_undo.as_ref()? {
            Undo::Change(lines) => {
                let first = lines.first()?;
                let line = first.new_line.or(first.old_line).unwrap_or(1);
                (
                    format!("Undo the change at line {line}? This cannot be taken back."),
                    "Revert Block",
                )
            }
            Undo::File(..) => (
                "Discard all unstaged changes in this file? This cannot be taken back.".to_owned(),
                "Discard Changes",
            ),
        };
        let eid = cx.entity_id();
        let buttons = h_flex()
            .gap_1()
            .flex_shrink_0()
            .child(
                Button::new(("diff-undo-confirm", eid))
                    .debug_selector(|| "diff-undo-confirm".into())
                    .xsmall()
                    .danger()
                    .label(answer)
                    .on_click(first_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        let undo = this.confirm_undo.take();
                        if !this.refuse_unsaved_edits(cx) {
                            match undo {
                                Some(Undo::Change(lines)) => {
                                    this.use_change(lines, BlockAction::Undo, cx);
                                }
                                Some(Undo::File(shown, scope)) => {
                                    this.discard_file(shown, scope, cx);
                                }
                                None => {}
                            }
                        }
                        cx.notify();
                    }))),
            )
            .child(
                Button::new(("diff-undo-cancel", eid))
                    .xsmall()
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.close_question(window, cx))),
            )
            .into_any_element();
        let question = render_calm_banner_strip(
            question,
            palette.danger.opacity(0.28),
            palette.danger.opacity(0.85),
            buttons,
            &palette,
        );
        Some(
            div()
                .track_focus(&self.question_focus)
                .child(question)
                .into_any_element(),
        )
    }

    pub(super) fn close_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_undo.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    pub(super) fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.surface.step_change(forward);
        cx.notify();
    }
}
