//! Async Source Control (Git) panel for Pure Editor Mode.
//!
//! All Git CLI calls (`git_status`, `git_stage`, `git_unstage`, `git_discard`,
//! `git_commit`) execute on `cx.background_executor().spawn(...)` with cancellable
//! `Task<()>` handles. Rendered changes are capped at `MAX_GIT_CHANGES` (300).

use gpui::{AnyElement, Context, Entity, FontWeight, Task, Window, div, prelude::*, px};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::{FileChange, ProjectRepositoryStatus};
use sage_domain::resource::ResourceRef;

use crate::runtime::MAX_GIT_CHANGES;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::{EditorRail, active_tab_resource, project_and_runtime, section_header};
use super::rail_rows::render_git_row;

pub(super) fn discard_key(res: &ResourceRef) -> String {
    format!("{}:{}", res.root_id, res.relative_path)
}

#[derive(Clone, Copy)]
pub(super) enum GitOp {
    Stage,
    Unstage,
    Discard,
}

impl GitOp {
    pub(super) const fn meta(self) -> (&'static str, IconName, &'static str) {
        match self {
            Self::Stage => ("git-stage", IconName::Plus, "Stage"),
            Self::Unstage => ("git-unstage", IconName::Minus, "Unstage"),
            Self::Discard => ("git-discard", IconName::Undo2, "Discard"),
        }
    }
}

struct GitWorkMeta {
    expected_pid: String,
    success_toast: Option<&'static str>,
    err_prefix: &'static str,
    clear_commit: bool,
}

pub(super) struct GitRailState {
    pub(super) commit_input: Entity<InputState>,
    pub(super) confirm_discard: Option<String>,
    busy: bool,
    clear_commit_pending: bool,
    git_task: Option<Task<()>>,
}

impl GitRailState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let commit_input = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message…"));
        Self {
            commit_input,
            confirm_discard: None,
            busy: false,
            clear_commit_pending: false,
            git_task: None,
        }
    }

    pub(super) fn clear_confirm_discard(&mut self) {
        self.confirm_discard = None;
    }

    pub(super) fn request_discard(&mut self, key: String, cx: &mut Context<EditorRail>) {
        self.confirm_discard = Some(key);
        cx.notify();
    }

    pub(super) fn cancel_discard(&mut self, cx: &mut Context<EditorRail>) {
        self.confirm_discard = None;
        cx.notify();
    }

    pub(super) fn confirm_discard_file(
        &mut self,
        state: &Entity<WorkbenchState>,
        resource: ResourceRef,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_discard = None;
        self.git_mutate(state, resource, GitOp::Discard, cx);
    }

    pub(super) fn flush_pending_clear(
        &mut self,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        if self.clear_commit_pending {
            self.clear_commit_pending = false;
            self.commit_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
        }
    }

    fn spawn_git_work(
        &mut self,
        meta: GitWorkMeta,
        work: impl FnOnce() -> Result<ProjectRepositoryStatus, String> + Send + 'static,
        cx: &mut Context<EditorRail>,
    ) {
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |rail, cx| {
                rail.git.busy = false;
                rail.git.git_task = None;
                match outcome {
                    Ok(status) => {
                        if meta.clear_commit {
                            rail.git.clear_commit_pending = true;
                        }
                        rail.state.update(cx, |st, cx| {
                            let same = st
                                .active_project
                                .as_ref()
                                .is_some_and(|p| p.id == meta.expected_pid);
                            if same {
                                st.repositories = status;
                                st.git_revision = st.git_revision.wrapping_add(1);
                            }
                            if let Some(msg) = meta.success_toast {
                                st.push_toast(msg, false);
                            }
                            cx.notify();
                        });
                    }
                    Err(err) => rail.state.update(cx, |st, cx| {
                        st.push_toast(format!("{}: {err}", meta.err_prefix), true);
                        cx.notify();
                    }),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn refresh_status(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_discard = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: None,
            err_prefix: "Git status failed",
            clear_commit: false,
        };
        self.spawn_git_work(
            meta,
            move || runtime.git_status(&pid).map_err(|e| e.to_string()),
            cx,
        );
    }

    pub(super) fn commit_staged(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        let message = self.commit_input.read(cx).value().trim().to_owned();
        if message.is_empty() || self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let root_id = {
            let st = state.read(cx);
            st.repositories
                .roots
                .first()
                .map(|r| r.root_id.clone())
                .or_else(|| {
                    st.active_project
                        .as_ref()
                        .and_then(|p| p.roots.first())
                        .map(|r| r.id.clone())
                })
        };
        let Some(root_id) = root_id else { return };
        self.confirm_discard = None;
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some("Committed staged changes"),
            err_prefix: "Commit failed",
            clear_commit: true,
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_commit(&pid, &root_id, &message)
                    .map_err(|e| e.to_string())?;
                runtime.git_status(&pid).map_err(|e| e.to_string())
            },
            cx,
        );
    }

    pub(super) fn git_mutate(
        &mut self,
        state: &Entity<WorkbenchState>,
        resource: ResourceRef,
        op: GitOp,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        self.confirm_discard = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: None,
            err_prefix: "Git action failed",
            clear_commit: false,
        };
        self.spawn_git_work(
            meta,
            move || {
                let res = match op {
                    GitOp::Stage => runtime.git_stage(&pid, &resource),
                    GitOp::Unstage => runtime.git_unstage(&pid, &resource),
                    GitOp::Discard => runtime.git_discard(&pid, &resource),
                };
                res.map_err(|e| e.to_string())?;
                runtime.git_status(&pid).map_err(|e| e.to_string())
            },
            cx,
        );
    }

    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let st = rail.state.read(cx);
        let active_res = active_tab_resource(st);
        let branch = st
            .repositories
            .roots
            .first()
            .and_then(|r| r.branch.clone())
            .unwrap_or_else(|| "detached".into());
        let overflowed = st.repositories.truncated
            || st
                .repositories
                .roots
                .iter()
                .any(|r| r.truncated || r.changes_overflowed);
        let changes: Vec<FileChange> = st
            .repositories
            .roots
            .iter()
            .flat_map(|r| r.changes.iter().cloned())
            .take(MAX_GIT_CHANGES)
            .collect();
        let truncated = overflowed || changes.len() >= MAX_GIT_CHANGES;
        let header = section_header(
            &format!("{branch} ({})", changes.len()),
            "rail-git-refresh",
            "Refresh Git status",
            palette,
            cx.listener(|this, _, _, cx| this.git.refresh_status(&this.state, cx)),
        );
        let has_commit_msg = !self.commit_input.read(cx).value().trim().is_empty();
        let has_staged = changes
            .iter()
            .any(|c| crate::state::git_status_is_staged(&c.index_status));
        let commit_ready = !self.busy && has_commit_msg && has_staged;
        let commit_box = v_flex()
            .p_2()
            .gap_1p5()
            .border_b_1()
            .border_color(palette.hairline)
            .child(Input::new(&self.commit_input).small())
            .child(
                h_flex()
                    .id("rail-git-commit")
                    .h(px(28.0))
                    .w_full()
                    .rounded(px(7.0))
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .when(commit_ready, |b| {
                        b.bg(palette.accent)
                            .text_color(palette.text_inverse)
                            .cursor_pointer()
                            .hover(move |s| s.opacity(0.92))
                    })
                    .when(!commit_ready, |b| {
                        b.bg(palette.row_selected)
                            .border_1()
                            .border_color(palette.hairline_strong)
                            .text_color(if self.busy {
                                palette.text_muted
                            } else {
                                palette.text_secondary
                            })
                            .when(!self.busy, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(palette.fill_soft))
                            })
                    })
                    .when(!self.busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.git.commit_staged(&this.state, cx);
                        }))
                    })
                    .child(if self.busy { "Working…" } else { "Commit" }),
            );
        let confirm_discard = self.confirm_discard.as_deref();
        let rows = changes.into_iter().enumerate().map(|(i, ch)| {
            render_git_row(
                i,
                ch,
                active_res.as_ref(),
                confirm_discard,
                self.busy,
                palette,
                cx,
            )
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(commit_box)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .gap(px(1.0))
                    .children(rows)
                    .when(truncated, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .text_xs()
                                .text_color(palette.warning)
                                .child(format!("Showing first {MAX_GIT_CHANGES} Git changes.")),
                        )
                    })
                    .overflow_y_scrollbar()
                    .id("rail-git-scroll"),
            )
            .into_any_element()
    }
}
