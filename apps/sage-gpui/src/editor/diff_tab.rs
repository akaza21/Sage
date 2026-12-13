//! Virtualized per-file Git diff viewer tab supporting async `scoped_file_diff`,
//! `WorkbenchState` live observation, precomputed Unified & Split word-emphasis rows,
//! horizontal scroll, line copy/selection, contextual Git actions, and inline comments.

use gpui::{
    ClipboardItem, Context, Entity, KeyDownEvent, ListAlignment, ListState, Subscription, Task,
    Window, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, v_flex};
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

use super::diff_inline::render_diff_toolbar;
use super::diff_model::PreparedDiff;
use super::diff_render::{MAX_DIFF_LINES, render_diff_content};
use super::tab_strip::open_tab_for_project;

pub(super) struct DiffTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) scope: Option<GitDiffScope>,
    pub(super) diff: Option<FileDiff>,
    pub(super) prepared: Option<PreparedDiff>,
    pub(super) list_state: ListState,
    pub(super) selected_row: Option<usize>,
    pub(super) load_error: Option<String>,
    pub(super) loading: bool,
    pub(super) busy: bool,
    pub(super) split_mode: bool,
    pub(super) comment_line: Option<(usize, u32)>,
    pub(super) comment_input: Entity<InputState>,
    focus_comment_pending: bool,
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
        let comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add a line comment for agent…"));
        let comment_sub = cx.subscribe_in(
            &comment_input,
            window,
            |this, _, ev: &InputEvent, win, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_inline_comment(win, cx);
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
            prepared: None,
            list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            selected_row: None,
            load_error: None,
            loading: true,
            busy: false,
            split_mode: false,
            comment_line: None,
            comment_input,
            focus_comment_pending: false,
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
            self.comment_line = None;
            self.selected_row = None;
            self.reload(cx);
        }
    }

    pub(super) fn set_split_mode(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split_mode != split {
            self.split_mode = split;
            self.comment_line = None;
            self.selected_row = None;
            self.rebuild_prepared();
            cx.notify();
        }
    }

    pub(super) fn rebuild_prepared(&mut self) {
        self.prepared = self
            .diff
            .as_ref()
            .filter(|d| !d.binary && !d.hunks.is_empty())
            .map(|d| PreparedDiff::build(d, self.split_mode, MAX_DIFF_LINES));
        self.sync_list_len();
    }

    fn sync_list_len(&mut self) {
        let len = self
            .prepared
            .as_ref()
            .map_or(0, |p| p.virtual_len(self.comment_line));
        self.list_state.reset(len);
    }

    pub(super) fn select_row(&mut self, row_idx: usize, cx: &mut Context<Self>) {
        self.selected_row = Some(row_idx);
        cx.notify();
    }

    pub(super) fn copy_selected_row(&self, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_row else {
            return;
        };
        if let Some(text) = self.prepared.as_ref().and_then(|p| p.row_raw_text(idx)) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.state.update(cx, |st, cx| {
                st.push_toast("Copied diff line to clipboard.", false);
                cx.notify();
            });
        }
    }

    pub(super) fn toggle_comment_line(
        &mut self,
        row_key: usize,
        line_no: u32,
        cx: &mut Context<Self>,
    ) {
        if self.comment_line == Some((row_key, line_no)) {
            self.comment_line = None;
        } else {
            self.comment_line = Some((row_key, line_no));
            self.focus_comment_pending = true;
        }
        self.sync_list_len();
        cx.notify();
    }

    pub(super) fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.comment_line = None;
        self.sync_list_len();
        cx.notify();
    }

    pub(super) fn submit_inline_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, line_no)) = self.comment_line else {
            return;
        };
        let body = self.comment_input.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let rel = &self.resource.relative_path;
        let base = rel.rsplit('/').next().unwrap_or(rel);
        let label = format!("Comment · {base}:{line_no}");
        let payload = format!("{rel}:{line_no}\n{body}");
        let attached = self.state.update(cx, |st, cx| {
            let chat_key = st
                .editor_review
                .session
                .as_ref()
                .map(|rev| rev.chat_id.clone())
                .or_else(|| st.active_chat_id.clone())
                .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
            let ok = st.push_context_chip(&chat_key, label.clone(), payload, cx);
            if ok {
                st.push_toast(format!("Attached {label} to review chat."), false);
                cx.notify();
            }
            ok
        });
        if attached {
            self.comment_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.comment_line = None;
            self.sync_list_len();
            cx.notify();
        }
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let pid = self.project_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        let scope = self.scope;
        self.loading = true;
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
                view.loading = false;
                view.diff_task = None;
                match result {
                    Ok(diff) => {
                        view.diff = Some(diff);
                        view.load_error = None;
                    }
                    Err(err) => {
                        view.diff = None;
                        view.load_error = Some(err);
                    }
                }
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
                        match diff_res {
                            Ok(diff) => {
                                view.diff = Some(diff);
                                view.load_error = None;
                            }
                            Err(err) => {
                                view.diff = None;
                                view.load_error = Some(err);
                            }
                        }
                        view.rebuild_prepared();
                    }
                    Err(err) => view.state.update(cx, |st, cx| {
                        st.push_toast(format!("Git action failed: {err}"), true);
                        cx.notify();
                    }),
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

impl Render for DiffTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_comment_pending {
            self.focus_comment_pending = false;
            self.comment_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        let palette = self.state.read(cx).palette();
        let mono_font = cx.theme().mono_font_family.clone();

        let content = render_diff_content(self, palette, &mono_font, cx);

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
