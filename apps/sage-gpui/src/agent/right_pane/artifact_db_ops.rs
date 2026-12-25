//! Right-pane reactive workbench observer, Artifacts lens sync, and off-thread
//! `artifacts.db` annotation persistence (`add`, `resolve`, `delete`).

use gpui::{Context, Entity, Window};
use sage_core::artifacts::CreateAnnotationInput;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::chat_pane::annotations::AnnotationItem;
use crate::runtime::BackendRuntime;
use crate::state::{RightPaneLens, WorkbenchState};

use super::AgentRightPane;
use super::artifact_annotations::{AnnotationDbOp, AnnotationDbTask};
use super::artifacts::suggest_artifact_path;
use super::header_model::resolve_artifact_update_focus;
use crate::ui::toast;

const MAX_PENDING_DB_OPS: usize = 64;

impl AgentRightPane {
    pub(super) fn on_workbench_state_changed(
        &mut self,
        state: &Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_open = self.focus_tracker.last_open;
        let prev_lens = self.focus_tracker.last_lens;
        let prev_rev = self.focus_tracker.last_artifacts_rev;
        let prev_chat = self.focus_tracker.last_chat_id.clone();

        let (sync_artifacts, cur_open, cur_lens, cur_rev, cur_chat, explicit_focus) =
            state.update(cx, |s, _| {
                let rev_bumped = s.artifacts_revision > prev_rev;
                let same_chat = s.active_chat_id == prev_chat;
                let explicit = s.pending_focus_artifact.is_some();
                if rev_bumped && same_chat {
                    let res = resolve_artifact_update_focus(
                        prev_open,
                        prev_lens,
                        s.right_pane_lens,
                        explicit,
                    );
                    if res.next_lens != s.right_pane_lens {
                        s.right_pane_lens = res.next_lens;
                        if !s.right_pane_tabs.contains(&RightPaneLens::Artifacts) {
                            s.right_pane_tabs.push(RightPaneLens::Artifacts);
                        }
                    }
                }
                let sync_art = matches!(
                    s.right_pane_lens,
                    RightPaneLens::Artifacts | RightPaneLens::NewTab
                );
                (
                    sync_art,
                    s.right_pane_open,
                    s.right_pane_lens,
                    s.artifacts_revision,
                    s.active_chat_id.clone(),
                    explicit,
                )
            });

        if cur_chat != prev_chat {
            self.focus_tracker.unread_artifacts = false;
        } else if cur_rev > prev_rev {
            let res = resolve_artifact_update_focus(prev_open, prev_lens, cur_lens, explicit_focus);
            if res.mark_unread {
                self.focus_tracker.unread_artifacts = true;
            } else if cur_lens == RightPaneLens::Artifacts {
                self.focus_tracker.unread_artifacts = false;
            }
        } else if cur_open && cur_lens == RightPaneLens::Artifacts {
            self.focus_tracker.unread_artifacts = false;
        }
        let agent_mode = state.read(cx).window_mode == WorkbenchWindowMode::Agent;
        if !(agent_mode && cur_open && cur_lens == RightPaneLens::Artifacts)
            || cur_chat != prev_chat
        {
            self.drop_html_live_capturing_thumb(cx);
        }
        if prev_open && !cur_open && self.focus.contains_focused(window, cx) {
            state.update(cx, |state, cx| {
                state.request_composer_focus();
                cx.notify();
            });
        }
        self.focus_tracker.last_open = cur_open;
        self.focus_tracker.last_lens = cur_lens;
        self.focus_tracker.last_artifacts_rev = cur_rev;
        self.focus_tracker.last_chat_id = cur_chat;
        if sync_artifacts {
            self.sync_db_artifacts_async(cx);
        }
        let on_new_tab = cur_open && cur_lens == RightPaneLens::NewTab;
        if on_new_tab && !self.last_probed_new_tab {
            self.last_probed_new_tab = true;
            self.probe_dev_servers_async(cx);
        } else if !on_new_tab {
            self.last_probed_new_tab = false;
        }
        self.sync_pinned_apps_async(cx);
        let rail_active = {
            let s = state.read(cx);
            let app_in_view = match s.window_mode {
                WorkbenchWindowMode::Surface => true,
                WorkbenchWindowMode::Agent => {
                    cur_open && matches!(cur_lens, RightPaneLens::Browser(_))
                }
                WorkbenchWindowMode::Editor => false,
            };
            app_in_view && s.overlay.is_none()
        };
        if rail_active {
            self.sync_rail_hover_prewarm(cx);
        } else {
            self.dismiss_rail_hover_prewarm(cx);
        }
        self.sync_browser_tabs_lifecycle(window, cx);
        cx.notify();
    }

    pub(super) fn sync_artifacts_lens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_db_artifacts_async(cx);
        let resolved = self.resolved_artifacts(self.state.read(cx));
        self.consume_pending_artifact_focus(&resolved, cx);
        let active = self.resolve_active_artifact(cx).map(|(cid, art)| {
            let suggested = suggest_artifact_path(&art);
            (cid, art.id, art.markdown, suggested)
        });
        self.sync_artifact_editor(active, window, cx);
    }

    pub(super) fn persist_add_annotation_async(
        &mut self,
        item: &AnnotationItem,
        version: u32,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, chat_id, _)) = self.active_db_context(cx) else {
            return;
        };
        let input = CreateAnnotationInput {
            id: item.id.clone(),
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            artifact_id: item.target_id.clone(),
            version: Some(i64::from(version.max(1))),
            quote: item.quote.clone(),
            anchor: item.anchor.clone(),
            comment: item.comment.clone(),
            now_ms: item.created_at_ms,
        };
        self.enqueue_annotation_db_op(item.target_id.clone(), AnnotationDbOp::Add(input), cx);
    }

    pub(super) fn persist_update_annotation_comment_async(
        &mut self,
        artifact_id: String,
        id: String,
        comment: String,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_annotation_db_op(
            artifact_id,
            AnnotationDbOp::UpdateComment { id, comment },
            cx,
        );
    }

    pub(super) fn persist_resolve_annotations_async(
        &mut self,
        artifact_id: String,
        updates: Vec<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        if !updates.is_empty() {
            self.enqueue_annotation_db_op(artifact_id, AnnotationDbOp::Resolve(updates), cx);
        }
    }

    pub(super) fn persist_delete_annotation_async(
        &mut self,
        artifact_id: String,
        id: String,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_annotation_db_op(artifact_id, AnnotationDbOp::Delete(id), cx);
    }

    pub(super) fn can_enqueue_annotation_db_op(
        &self,
        from_db: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if from_db && self.artifact_annotations.persist_queue.len() >= MAX_PENDING_DB_OPS {
            toast(&self.state, "Too many pending comment saves.", true, cx);
            return false;
        }
        true
    }

    fn enqueue_annotation_db_op(
        &mut self,
        artifact_id: String,
        op: AnnotationDbOp,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, chat_id, _)) = self.active_db_context(cx) else {
            return;
        };
        if !self.can_enqueue_annotation_db_op(true, cx) {
            return;
        }
        self.artifact_annotations
            .persist_queue
            .push_back(AnnotationDbTask {
                project_id,
                chat_id,
                artifact_id,
                op,
            });
        if self.artifact_annotations.persist_task.is_none() {
            self.drain_annotation_db_queue(cx);
        }
    }

    fn drain_annotation_db_queue(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.artifact_annotations.persist_queue.pop_front() else {
            self.artifact_annotations.persist_task = None;
            if self.artifact_annotations.deferred_db_sync {
                self.artifact_annotations.deferred_db_sync = false;
                self.state.update(cx, |s, cx| {
                    s.artifacts_revision = s.artifacts_revision.wrapping_add(1);
                    s.sync_overview_db_artifacts_async(cx);
                });
            }
            return;
        };
        let rt = self.state.read(cx).runtime.clone();
        self.artifact_annotations.persist_task = Some(cx.spawn(async move |this, cx| {
            let err_msg = cx
                .background_executor()
                .spawn(async move { run_annotation_db_task(&rt, task) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.artifact_annotations.persist_task = None;
                if let Some(msg) = err_msg {
                    pane.artifact_annotations.deferred_db_sync = true;
                    toast(&pane.state, msg, true, cx);
                }
                pane.drain_annotation_db_queue(cx);
            });
        }));
    }

    fn active_db_context(&self, cx: &Context<Self>) -> Option<(String, String, BackendRuntime)> {
        let s = self.state.read(cx);
        Some((
            s.active_project.as_ref()?.id.clone(),
            s.active_chat_id.clone()?,
            s.runtime.clone(),
        ))
    }
}

fn run_annotation_db_task(rt: &BackendRuntime, task: AnnotationDbTask) -> Option<String> {
    let (pid, cid, aid) = (&task.project_id, &task.chat_id, &task.artifact_id);
    match task.op {
        AnnotationDbOp::Add(input) => rt
            .add_artifact_annotation(&input)
            .err()
            .map(|e| format!("Failed to persist comment: {e}")),
        AnnotationDbOp::UpdateComment { id, comment } => rt
            .update_artifact_annotation(pid, cid, aid, &id, &comment)
            .err()
            .map(|e| format!("Failed to update comment: {e}")),
        AnnotationDbOp::Resolve(updates) => {
            let mut first_err = None;
            for (id, resolved) in updates {
                if let Err(e) = rt.resolve_artifact_annotation(pid, cid, aid, &id, resolved)
                    && first_err.is_none()
                {
                    first_err = Some(format!("Failed to update comment status: {e}"));
                }
            }
            first_err
        }
        AnnotationDbOp::Delete(id) => rt
            .delete_artifact_annotation(pid, cid, aid, &id)
            .err()
            .map(|e| format!("Failed to delete comment: {e}")),
    }
}
