use std::sync::Arc;

use gpui::{AnyElement, Context, Div, Entity, Hsla, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex};
use sage_domain::editor::FileDiff;
use sage_git::diff::GitDiffScope;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::code_options::{CodeOptions, shows_side_by_side};
use super::comment_box::with_open_comment;
use super::diff_model::{DIFF_CHUNK_STEP, PreparedDiff};
use super::diff_surface::DiffHost;
use super::diff_syntax::{LoadedDiff, load_diff};
use super::diff_tab::{DiffTabView, revisions};
use super::git_rules::is_safe_discard;
use super::review_bar::reviewed_chat;

pub(crate) fn render_diff_notice<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    diff: Option<&Result<FileDiff, String>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let (message, is_error) = match diff {
        None => {
            let id = format!("diff-skeleton-{}", ent.entity_id());
            let skeleton = crate::loading::render_list_skeleton(id, 6, palette, true);
            return Some(
                div()
                    .flex_1()
                    .size_full()
                    .p(px(16.0))
                    .child(skeleton)
                    .into_any_element(),
            );
        }
        Some(Err(err)) => (format!("Unable to load diff: {err}"), true),
        Some(Ok(d)) if d.binary => ("Binary file — inline diff unavailable.".to_owned(), false),
        Some(Ok(d)) if d.hunks.is_empty() => (empty_msg.to_owned(), false),
        Some(Ok(_)) => return None,
    };
    Some(with_open_comment(
        host,
        ent,
        empty_notice(message, palette, is_error),
        palette,
    ))
}

pub(super) fn line_num(
    num: Option<u32>,
    width: f32,
    border_right: bool,
    palette: SagePalette,
) -> Div {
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
                .rounded(gpui::px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_sm()
                .text_color(fg)
                .child(message),
        )
        .into_any_element()
}

pub(super) fn section_row(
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
            self.reload(cx);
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
        self.cached_options = CodeOptions::read(&self.state.read(cx).editor_settings, cx);
        if self.is_visible_in_editor(self.state.read(cx)) {
            self.needs_reload = false;
            self.reload(cx);
        } else {
            self.needs_reload = true;
        }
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
        let Some(shared) = self.shared_diff.clone() else {
            self.prepare_task = None;
            self.surface.set_prepared(None);
            return;
        };
        let split_mode = self.split_mode && !self.shares_window;
        let max_lines = self.max_lines;
        let open_folds = self.surface.open_folds.clone();
        self.prepare_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    PreparedDiff::build_folded(&shared, split_mode, max_lines, &open_folds)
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
        let (scope, reviewed) = (self.scope.clone(), self.reviewed.clone());
        let theme = self.code_theme.clone();
        move |runtime| load_diff(runtime, &project_id, &resource, scope, reviewed, &theme)
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_count = self.reload_count.saturating_add(1);
        let load_seq = self.reload_count;
        self.needs_reload = false;
        self.code_theme = cx.theme().highlight_theme.clone();
        let (load, runtime) = (self.diff_loader(), self.state.read(cx).runtime.clone());
        let split_mode = self.split_mode && !self.shares_window;
        let max_lines = self.max_lines;
        let open_folds = self.surface.open_folds.clone();
        let generation = self.next_prepare_gen();
        self.prepare_task = None;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let (loaded, shared, prepared) = cx
                .background_spawn(async move {
                    let loaded = load(&runtime);
                    let (shared, prepared) =
                        PreparedDiff::prepare_loaded(&loaded.0, split_mode, max_lines, &open_folds);
                    (loaded, shared, prepared)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.reload_count != load_seq {
                    return;
                }
                if view.prepare_gen == generation {
                    view.show_diff_with_prepared(loaded, shared, prepared, cx);
                } else {
                    view.show_diff_with_prepared(loaded, shared, None, cx);
                    view.rebuild_prepared(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn show_diff_with_prepared(
        &mut self,
        (diff, syntax, is_saved): LoadedDiff,
        shared: Option<Arc<FileDiff>>,
        prepared: Option<PreparedDiff>,
        cx: &mut Context<Self>,
    ) {
        self.diff_task = None;
        let old = self.diff.take().and_then(Result::ok);
        self.surface.follow_comment(old, diff.as_ref().ok());
        self.diff = Some(diff);
        self.shared_diff = shared;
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
                    .text_xs()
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
}

impl super::EditorView {
    pub fn active_code_text(&self, cx: &gpui::App) -> Option<String> {
        self.active_code_view(cx)
            .map(|v| v.read(cx).editor.read(cx).text().to_string())
    }

    pub fn active_diff_rows(&self, cx: &gpui::App) -> Option<Vec<String>> {
        let view = self.active_diff_view(cx)?;
        let prepared = view.read(cx).surface.prepared.as_ref()?;
        Some(
            (0..prepared.rows.len())
                .filter_map(|i| prepared.row_raw_text(i))
                .collect(),
        )
    }
}
