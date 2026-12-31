use std::sync::Arc;

use gpui::{AnyElement, Context, Entity, prelude::*};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};
use sage_git::diff::GitDiffScope;

use crate::runtime::BackendRuntime;
use crate::state::{EditorTab, WorkbenchState};
use crate::theme::{SagePalette, ui_px};

use super::code_options::{CodeOptions, shows_side_by_side};
pub(super) use super::diff_chrome::{line_num, section_row};
pub(crate) use super::diff_chrome::{render_diff_notice, render_patch_notice};
use super::diff_model::{DIFF_CHUNK_STEP, PreparedDiff};
use super::diff_syntax::{DiffSyntax, LoadedDiff, load_diff};
use super::diff_tab::{DiffTabView, revisions};
use super::git_rules::is_safe_discard;
use super::review_bar::reviewed_chat;

impl DiffTabView {
    pub(super) fn is_visible_in_editor(&self, st: &WorkbenchState) -> bool {
        !self.in_unfinished_reviews
            && st.is_diff_tab_visible(self.side, &self.tab_id, &self.project_id, &self.resource)
    }

    pub(super) fn handle_state_change(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) {
        let (revisions, settings_rev, palette_sig, reviewed, visible, side_by_side, shares_window) = {
            let st = state.read(cx);
            let shown = self.reviewed.as_ref();
            let reviewed = reviewed_chat(st)
                .filter(|next| shown.is_some_and(|shown| shown.0 == next.0))
                .or_else(|| shown.cloned());
            (
                revisions(st),
                st.editor_settings_revision,
                (st.theme, st.dark_preset),
                reviewed,
                self.is_visible_in_editor(st),
                shows_side_by_side(&st.editor_settings),
                st.has_two_editor_sides(),
            )
        };
        let mut reloaded = false;
        if revisions != self.last_revisions || reviewed != self.reviewed {
            self.last_revisions = revisions;
            self.reviewed = reviewed;
            if !matches!(self.scope, Some(GitDiffScope::Commit(_))) {
                if visible {
                    self.needs_reload = false;
                    self.reload(cx);
                    reloaded = true;
                } else {
                    self.needs_reload = true;
                }
            }
        }
        if visible && std::mem::take(&mut self.needs_reload) && !reloaded {
            self.needs_rehighlight = false;
            self.reload(cx);
        } else if visible && std::mem::take(&mut self.needs_rehighlight) && !reloaded {
            self.rehighlight_only(cx);
        }
        let mut changed = false;
        if settings_rev != self.last_settings_rev {
            self.last_settings_rev = settings_rev;
            self.cached_options = CodeOptions::read(&state.read(cx).editor_settings, cx);
            self.surface.sync_list_len();
            changed = true;
        }
        if palette_sig != self.last_palette_sig {
            self.last_palette_sig = palette_sig;
            changed = true;
        }
        if visible && self.follow_layout_values(side_by_side, shares_window, cx) {
            changed = true;
        }
        if changed && visible {
            cx.notify();
        }
    }

    pub(super) fn handle_theme_change(&mut self, cx: &mut Context<Self>) {
        if self.code_theme == cx.theme().highlight_theme {
            return;
        }
        self.code_theme = cx.theme().highlight_theme.clone();
        self.cached_options = CodeOptions::read(&self.state.read(cx).editor_settings, cx);
        if self.patch.is_none() || self.needs_reload {
            if self.is_visible_in_editor(self.state.read(cx)) {
                self.needs_reload = false;
                self.needs_rehighlight = false;
                self.reload(cx);
            } else {
                self.needs_reload = true;
            }
            return;
        }
        if self.is_visible_in_editor(self.state.read(cx)) {
            self.needs_rehighlight = false;
            self.rehighlight_only(cx);
        } else {
            self.needs_rehighlight = true;
        }
    }

    pub(super) fn rehighlight_only(&mut self, cx: &mut Context<Self>) {
        self.syntax_gen = self.syntax_gen.wrapping_add(1);
        let syntax_gen = self.syntax_gen;
        let Some(Ok(patch)) = self.patch.as_ref() else {
            self.syntax_task = None;
            return;
        };
        let patch = Arc::clone(patch);
        let path = self.resource.relative_path.clone();
        let theme = self.code_theme.clone();
        self.syntax_task = Some(cx.spawn(async move |this, cx| {
            let syntax = cx
                .background_spawn(async move { DiffSyntax::of(patch.file_diff(), &path, &theme) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.syntax_gen == syntax_gen {
                    view.syntax_task = None;
                    view.surface.syntax = syntax;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn follow_layout(&mut self, cx: &mut Context<Self>) {
        let (side_by_side, shares_window, settings_rev) = {
            let st = self.state.read(cx);
            (
                shows_side_by_side(&st.editor_settings),
                st.has_two_editor_sides(),
                st.editor_settings_revision,
            )
        };
        if settings_rev != self.last_settings_rev {
            self.last_settings_rev = settings_rev;
            self.cached_options = CodeOptions::read(&self.state.read(cx).editor_settings, cx);
        }
        let _ = self.follow_layout_values(side_by_side, shares_window, cx);
    }

    pub(super) fn follow_layout_values(
        &mut self,
        side_by_side: bool,
        shares_window: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        if std::mem::replace(&mut self.side_by_side_setting, side_by_side) != side_by_side
            && self.split_mode != side_by_side
        {
            self.toggle_side_by_side(cx);
            changed = true;
        }
        if std::mem::replace(&mut self.shares_window, shares_window) != shares_window
            && self.split_mode
        {
            self.surface.selected_row = None;
            self.rebuild_prepared(cx);
            changed = true;
        }
        changed
    }

    pub(super) fn toggle_side_by_side(&mut self, cx: &mut Context<Self>) {
        self.split_mode = !self.split_mode;
        self.surface.reset_interaction();
        self.rebuild_prepared(cx);
        cx.notify();
    }

    pub(super) fn load_more_lines(&mut self, cx: &mut Context<Self>) {
        self.max_lines = self.max_lines.saturating_add(DIFF_CHUNK_STEP);
        self.rebuild_prepared(cx);
        cx.notify();
    }

    pub(super) fn next_prepare_gen(&mut self) -> u64 {
        self.prepare_gen = self.prepare_gen.wrapping_add(1);
        self.prepare_gen
    }

    pub(super) fn rebuild_prepared(&mut self, cx: &mut Context<Self>) {
        let generation = self.next_prepare_gen();
        let Some(Ok(patch)) = self
            .patch
            .as_ref()
            .filter(|res| res.as_ref().is_ok_and(|patch| !patch.is_empty_or_binary()))
        else {
            self.prepare_task = None;
            self.surface.set_prepared(None);
            return;
        };
        let patch = Arc::clone(patch);
        let split_mode = self.split_mode && !self.shares_window;
        let max_lines = self.max_lines;
        let open_folds = self.surface.open_folds.clone();
        self.prepare_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    PreparedDiff::project(&patch, split_mode, max_lines, Some(&open_folds))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.prepare_gen != generation {
                    return;
                }
                view.prepare_task = None;
                view.apply_prepared(prepared, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn apply_prepared(&mut self, prepared: PreparedDiff, cx: &mut Context<Self>) {
        let fold = self
            .surface
            .comment
            .as_ref()
            .and_then(|c| c.hidden_in(&prepared));
        if let Some(fold) = fold
            && self.surface.open_folds.insert(fold)
        {
            self.rebuild_prepared(cx);
            return;
        }
        self.surface.set_prepared(Some(prepared));
    }

    pub(super) fn diff_loader(&self) -> impl FnOnce(&BackendRuntime) -> LoadedDiff + Send + use<> {
        let (project_id, resource) = (self.project_id.clone(), self.resource.clone());
        let (scope, reviewed, revs) = (
            self.scope.clone(),
            self.reviewed.clone(),
            self.last_revisions,
        );
        let theme = self.code_theme.clone();
        move |runtime| {
            load_diff(
                runtime,
                &project_id,
                &resource,
                scope,
                reviewed,
                revs,
                &theme,
            )
        }
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_count = self.reload_count.saturating_add(1);
        let load_seq = self.reload_count;
        self.needs_reload = false;
        self.needs_rehighlight = false;
        self.syntax_task = None;
        self.code_theme = cx.theme().highlight_theme.clone();
        let (load, runtime) = (self.diff_loader(), self.state.read(cx).runtime.clone());
        let split_mode = self.split_mode && !self.shares_window;
        let max_lines = self.max_lines;
        let open_folds = self.surface.open_folds.clone();
        let generation = self.next_prepare_gen();
        self.prepare_task = None;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let (loaded, prepared) = cx
                .background_spawn(async move {
                    let loaded = load(&runtime);
                    let prepared = PreparedDiff::prepare_loaded_patch(
                        &loaded.0,
                        split_mode,
                        max_lines,
                        &open_folds,
                    );
                    (loaded, prepared)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.reload_count != load_seq {
                    return;
                }
                if view.prepare_gen == generation {
                    view.show_diff_with_prepared(loaded, prepared, cx);
                } else {
                    view.show_diff_with_prepared(loaded, None, cx);
                    view.rebuild_prepared(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn show_diff_with_prepared(
        &mut self,
        (patch, syntax, is_saved): LoadedDiff,
        prepared: Option<PreparedDiff>,
        cx: &mut Context<Self>,
    ) {
        self.diff_task = None;
        self.syntax_task = None;
        let old = self.patch.take().and_then(Result::ok);
        let next = patch.as_ref().ok().map(|p| p.file_diff());
        self.surface.follow_comment_patch(old, next);
        self.patch = Some(patch);
        self.surface.syntax = syntax;
        self.shows_saved_edits = is_saved;
        let shows_git_changes = self.shows_git_changes() && !is_saved;
        let roots = self.state.read(cx).repositories.roots.iter();
        let change = roots
            .flat_map(|root| &root.changes)
            .find(|change| shows_git_changes && change.resource == self.resource);
        self.file_can_be_discarded = change.is_some_and(is_safe_discard);
        self.changes_can_be_used_alone = change.is_some_and(|change| match self.scope {
            Some(GitDiffScope::Staged) => change.index_status == "modified",
            _ => change.worktree_status == "modified",
        });
        match prepared {
            Some(prepared) => self.apply_prepared(prepared, cx),
            None => self.surface.set_prepared(None),
        }
    }

    pub(super) fn render_load_more_bar(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.surface
            .prepared
            .as_ref()
            .is_some_and(|p| p.hit_cap)
            .then(|| {
                let eid = cx.entity_id();
                h_flex()
                    .flex_shrink_0()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .bg(palette.subcard)
                    .border_t_1()
                    .border_color(palette.hairline)
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .child(format!("Showing first {} diff lines.", self.max_lines))
                    .child(
                        Button::new(("diff-load-more", eid))
                            .debug_selector(|| "diff-load-more".into())
                            .xsmall()
                            .ghost()
                            .label(format!("Load next {DIFF_CHUNK_STEP} lines"))
                            .on_click(cx.listener(|this, _, _, cx| this.load_more_lines(cx))),
                    )
                    .into_any_element()
            })
    }

    pub(super) fn is_review(&self) -> bool {
        self.tab_id == EditorTab::REVIEW_ID
    }

    pub(super) fn open_file(&mut self, cx: &mut Context<Self>) {
        let (project_id, resource) = (self.project_id.clone(), self.resource.clone());
        self.state.update(cx, |state, cx| {
            state.open_file_tab_for_project(project_id, resource, cx);
        });
    }
}
