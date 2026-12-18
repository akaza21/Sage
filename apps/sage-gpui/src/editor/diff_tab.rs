//! Virtualized per-file Git diff viewer tab supporting async `scoped_file_diff`,
//! `WorkbenchState` live observation, precomputed Unified & Split word-emphasis rows,
//! horizontal scroll, line copy/selection, contextual Git actions, and inline comments.

use gpui::{App, Context, Entity, KeyDownEvent, Subscription, Task, Window, prelude::*};
use gpui_component::input::InputEvent;
use gpui_component::{ActiveTheme as _, v_flex};
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::state::WorkbenchState;

use super::diff_inline::render_diff_toolbar;
use super::diff_model::PreparedDiff;
use super::diff_render::{DiffListChrome, render_diff_body};
use super::diff_surface::{CommentDestination, DiffHost, DiffSurface, submit_inline_comment};
use super::tab_strip::open_tab_for_project;
use crate::ui::copy_and_toast;
use crate::ui::toast;

const MAX_DIFF_LINES: usize = 2_000;

pub(super) struct DiffTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) scope: Option<GitDiffScope>,
    diff: Option<Result<FileDiff, String>>,
    pub(super) surface: DiffSurface,
    pub(super) busy: bool,
    pub(super) split_mode: bool,
    last_git_rev: u64,
    last_save_rev: u64,
    last_theme_sig: (u8, u8),
    diff_task: Option<Task<()>>,
    git_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

pub(super) fn same_diff_scope(a: Option<GitDiffScope>, b: Option<GitDiffScope>) -> bool {
    matches!(
        (a, b),
        (None, None)
            | (Some(GitDiffScope::Staged), Some(GitDiffScope::Staged))
            | (Some(GitDiffScope::Unstaged), Some(GitDiffScope::Unstaged))
    )
}

impl DiffTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        initial_scope: Option<GitDiffScope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let surface = DiffSurface::new("Add a line comment for agent…", window, cx);
        let comment_sub = cx.subscribe_in(
            &surface.comment_input,
            window,
            |this, _, ev: &InputEvent, win, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    submit_inline_comment(this, win, cx);
                }
            },
        );
        let (git_rev, save_rev, theme_sig) = {
            let st = state.read(cx);
            (
                st.git_revision,
                st.editor_save_revision,
                (st.theme as u8, st.dark_preset as u8),
            )
        };
        let state_sub = cx.observe(&state, |this, state, cx| {
            let (next_git, next_save, next_theme) = {
                let st = state.read(cx);
                (
                    st.git_revision,
                    st.editor_save_revision,
                    (st.theme as u8, st.dark_preset as u8),
                )
            };
            if next_git != this.last_git_rev || next_save != this.last_save_rev {
                this.last_git_rev = next_git;
                this.last_save_rev = next_save;
                this.reload(cx);
            } else if next_theme != this.last_theme_sig {
                this.last_theme_sig = next_theme;
                cx.notify();
            }
        });
        let mut this = Self {
            state,
            tab_id,
            project_id,
            resource,
            scope: initial_scope,
            diff: None,
            surface,
            busy: false,
            split_mode: false,
            last_git_rev: git_rev,
            last_save_rev: save_rev,
            last_theme_sig: theme_sig,
            diff_task: None,
            git_task: None,
            _subs: vec![comment_sub, state_sub],
        };
        this.reload(cx);
        this
    }

    pub(super) fn set_scope(&mut self, scope: Option<GitDiffScope>, cx: &mut Context<Self>) {
        if !same_diff_scope(self.scope, scope) {
            self.scope = scope;
            self.surface.reset_interaction();
            self.reload(cx);
        }
    }

    pub(super) fn set_split_mode(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split_mode != split {
            self.split_mode = split;
            self.surface.reset_interaction();
            self.rebuild_prepared();
            cx.notify();
        }
    }

    pub(super) fn rebuild_prepared(&mut self) {
        let prepared = self
            .diff
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .filter(|d| !d.binary && !d.hunks.is_empty())
            .map(|d| PreparedDiff::build(d, self.split_mode, MAX_DIFF_LINES));
        self.surface.set_prepared(prepared);
    }

    fn copy_selected_row(&self, cx: &mut Context<Self>) {
        let text = self.surface.selected_row.and_then(|idx| {
            self.surface
                .prepared
                .as_ref()
                .and_then(|p| p.row_raw_text(idx))
        });
        if let Some(text) = text {
            copy_and_toast(&self.state, text, "Copied diff line to clipboard.", cx);
        }
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let pid = self.project_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        let scope = self.scope;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .git_scoped_file_diff(&pid, &resource, scope)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.diff_task = None;
                view.diff = Some(result);
                view.rebuild_prepared();
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn mutate_git(&mut self, stage: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let pid = self.project_id.clone();
        let expected_pid = pid.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        let scope = self.scope;
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let op = if stage {
                        runtime.git_stage(&pid, &resource)
                    } else {
                        runtime.git_unstage(&pid, &resource)
                    };
                    op.map_err(|e| e.to_string())?;
                    let status = runtime.git_status(&pid).ok();
                    let diff = runtime
                        .git_scoped_file_diff(&pid, &resource, scope)
                        .map_err(|e| e.to_string());
                    Ok::<_, String>((status, diff))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.git_task = None;
                match outcome {
                    Ok((status, diff_res)) => {
                        let action = if stage { "Staged" } else { "Unstaged" };
                        let rel = view.resource.relative_path.clone();
                        view.state.update(cx, |st, cx| {
                            if let Some(repo) = status
                                && st
                                    .active_project
                                    .as_ref()
                                    .is_some_and(|p| p.id == expected_pid)
                            {
                                st.repositories = repo;
                                st.git_revision = st.git_revision.wrapping_add(1);
                                view.last_git_rev = st.git_revision;
                            }
                            st.push_toast(format!("{action} {rel}"), false);
                            cx.notify();
                        });
                        view.diff = Some(diff_res);
                        view.rebuild_prepared();
                    }
                    Err(err) => toast(&view.state, format!("Git action failed: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn open_file(&mut self, cx: &mut Context<Self>) {
        open_tab_for_project(
            &self.state,
            self.project_id.clone(),
            self.resource.clone(),
            false,
            cx,
        );
    }
}

impl DiffHost for DiffTabView {
    fn diff_surface(&self) -> &DiffSurface {
        &self.surface
    }

    fn diff_surface_mut(&mut self) -> &mut DiffSurface {
        &mut self.surface
    }

    fn workbench(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn comment_destination(&self) -> CommentDestination {
        CommentDestination::ReviewChat
    }

    fn comment_path(&self, _: &App) -> String {
        self.resource.relative_path.clone()
    }
}

impl Render for DiffTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.surface.focus_pending_comment(window, cx);
        let palette = self.state.read(cx).palette();
        let mono_font = cx.theme().mono_font_family.clone();

        let empty_msg = match self.scope {
            Some(GitDiffScope::Staged) => "No staged diff hunks for this file.",
            Some(GitDiffScope::Unstaged) => "No unstaged diff hunks for this file.",
            None => "No working-tree diff hunks for this file.",
        };
        let chrome = DiffListChrome {
            hscroll_id: format!("diff-hscroll-{}", self.tab_id).into(),
            bg: Some(palette.card),
            bottom_pad: 0.0,
        };
        let content = render_diff_body(
            self,
            cx.entity(),
            self.diff.as_ref(),
            empty_msg,
            chrome,
            palette,
            mono_font,
        );

        v_flex()
            .size_full()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let copy_mod = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                if copy_mod && ev.keystroke.key.eq_ignore_ascii_case("c") {
                    this.copy_selected_row(cx);
                }
            }))
            .child(render_diff_toolbar(self, palette, cx))
            .child(content)
    }
}
