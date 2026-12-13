//! Per-file Git diff viewer tab supporting async background diff loading,
//! Unified & Split modes with word-level emphasis, stage/unstage, and inline
//! line comments attached to the active review chat via `push_context_chip`.

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, v_flex};
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

use super::diff_inline::{empty_notice, render_diff_toolbar};
use super::diff_render::build_diff_rows;
use super::tab_strip::open_tab_for_project;

pub(super) struct DiffTabView {
    state: Entity<WorkbenchState>,
    tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) diff: Option<FileDiff>,
    load_error: Option<String>,
    loading: bool,
    pub(super) busy: bool,
    pub(super) split_mode: bool,
    pub(super) comment_line: Option<(usize, u32)>,
    pub(super) comment_input: Entity<InputState>,
    focus_comment_pending: bool,
    diff_task: Option<Task<()>>,
    git_task: Option<Task<()>>,
    _comment_sub: Subscription,
}

impl DiffTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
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
        let mut this = Self {
            state,
            tab_id,
            project_id,
            resource,
            diff: None,
            load_error: None,
            loading: true,
            busy: false,
            split_mode: false,
            comment_line: None,
            comment_input,
            focus_comment_pending: false,
            diff_task: None,
            git_task: None,
            _comment_sub: comment_sub,
        };
        this.reload(cx);
        this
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
        cx.notify();
    }

    pub(super) fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.comment_line = None;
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
            cx.notify();
        }
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let pid = self.project_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        self.loading = true;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .git_file_diff(&pid, &resource)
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
                        .git_file_diff(&pid, &resource)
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

        let content: AnyElement = if let Some(err) = &self.load_error {
            empty_notice(format!("Unable to load diff: {err}"), palette, true)
        } else if let Some(diff) = &self.diff {
            if diff.binary {
                empty_notice(
                    "Binary file — inline diff unavailable.".into(),
                    palette,
                    false,
                )
            } else if diff.hunks.is_empty() {
                empty_notice(
                    "No working-tree diff hunks for this file.".into(),
                    palette,
                    false,
                )
            } else {
                let rows = build_diff_rows(self, diff, self.split_mode, palette, &mono_font, cx);
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(palette.card)
                    .children(rows)
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("diff-scroll-{}", self.tab_id)))
                    .into_any_element()
            }
        } else if self.loading {
            empty_notice("Loading diff…".into(), palette, false)
        } else {
            empty_notice("No diff loaded.".into(), palette, false)
        };

        v_flex()
            .size_full()
            .overflow_hidden()
            .child(render_diff_toolbar(self, palette, cx))
            .child(content)
    }
}
