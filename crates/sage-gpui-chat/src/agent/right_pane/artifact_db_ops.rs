use gpui::{AppContext as _, Context, Entity, Window};
use sage_core::artifacts::CreateAnnotationInput;
use sage_domain::chat::WorkbenchWindowMode;

use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};

use super::AgentRightPane;
use super::header_model::{RightPaneFocusTracker, lens_after_artifact};
use sage_gpui_core::ui::toast;

const MAX_PENDING_DB_OPS: usize = 64;

pub(super) enum AnnotationDbOp {
    Add(CreateAnnotationInput),
    UpdateComment { id: String, comment: String },
    Resolve(Vec<(String, bool)>),
    Delete(String),
}

pub(super) struct AnnotationDbTask {
    pub(super) project_id: String,
    pub(super) chat_id: String,
    pub(super) artifact_id: String,
    pub(super) op: AnnotationDbOp,
}

impl AgentRightPane {
    pub(super) fn on_workbench_state_changed(
        &mut self,
        state: &Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = &self.focus_tracker;
        let (same_chat, artifact_arrived, lens) = {
            let s = state.read(cx);
            (
                s.active_chat_id == before.last_chat_id,
                s.artifacts_revision > before.last_artifacts_rev,
                lens_after_artifact(
                    before.last_open,
                    before.last_lens,
                    s.right_pane_lens,
                    s.pending_focus_artifact.is_some(),
                ),
            )
        };
        if same_chat && artifact_arrived {
            state.update(cx, |s, _| {
                if lens != s.right_pane_lens {
                    s.right_pane_lens = lens;
                    if !s.right_pane_tabs.contains(&RightPaneLens::Artifacts) {
                        s.right_pane_tabs.push(RightPaneLens::Artifacts);
                    }
                }
            });
        }
        let s = state.read(cx);
        let (open, lens, mode) = (s.right_pane_open, s.right_pane_lens, s.window_mode);
        let mut now = RightPaneFocusTracker::new(s);
        now.unread_artifacts = same_chat
            && if artifact_arrived {
                lens != RightPaneLens::Artifacts
            } else {
                self.focus_tracker.unread_artifacts && !(open && lens == RightPaneLens::Artifacts)
            };
        let was_open = std::mem::replace(&mut self.focus_tracker, now).last_open;
        let app_in_view = !s.is_covered()
            && match mode {
                WorkbenchWindowMode::Surface => true,
                WorkbenchWindowMode::Agent => open && matches!(lens, RightPaneLens::Browser(_)),
                WorkbenchWindowMode::Editor => false,
            };
        if !(same_chat
            && mode == WorkbenchWindowMode::Agent
            && open
            && lens == RightPaneLens::Artifacts)
        {
            self.drop_html_live_capturing_thumb(cx);
        }
        self.stop_hidden_dictation(cx);
        if was_open && !open && self.focus.contains_focused(window, cx) {
            state.update(cx, |state, cx| {
                state.request_composer_focus();
                cx.notify();
            });
        }
        if matches!(lens, RightPaneLens::Artifacts | RightPaneLens::NewTab) {
            self.sync_db_artifacts_async(cx);
        }
        let on_new_tab = open && lens == RightPaneLens::NewTab;
        if on_new_tab && !self.last_probed_new_tab {
            self.probe_dev_servers_async(cx);
        }
        self.last_probed_new_tab = on_new_tab;
        self.sync_pinned_apps_async(cx);
        if app_in_view {
            self.sync_rail_hover_prewarm(cx);
        } else {
            self.dismiss_rail_hover_prewarm(cx);
        }
        self.sync_browser_tabs_lifecycle(window, cx);
        cx.notify();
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

    pub(super) fn enqueue_annotation_db_op(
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
        self.artifact_annotations.deferred_db_sync = true;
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
            let failed = cx
                .background_spawn(async move { run_annotation_db_task(&rt, task) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.artifact_annotations.persist_task = None;
                if let Some(msg) = failed {
                    pane.artifact_annotations.deferred_db_sync = true;
                    toast(&pane.state, msg, true, cx);
                }
                pane.drain_annotation_db_queue(cx);
            });
        }));
    }

    pub(super) fn active_db_context(
        &self,
        cx: &Context<Self>,
    ) -> Option<(String, String, BackendRuntime)> {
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
    let (action, result) = match task.op {
        AnnotationDbOp::Add(input) => (
            "persist comment",
            rt.add_artifact_annotation(&input).map(drop),
        ),
        AnnotationDbOp::UpdateComment { id, comment } => (
            "update comment",
            rt.update_artifact_annotation(pid, cid, aid, &id, &comment)
                .map(drop),
        ),
        AnnotationDbOp::Resolve(updates) => {
            let mut result = Ok(());
            for (id, resolved) in updates {
                let saved = rt.resolve_artifact_annotation(pid, cid, aid, &id, resolved);
                result = result.and(saved.map(drop));
            }
            ("update comment status", result)
        }
        AnnotationDbOp::Delete(id) => (
            "delete comment",
            rt.delete_artifact_annotation(pid, cid, aid, &id).map(drop),
        ),
    };
    result
        .err()
        .map(|error| format!("Could not {action}: {error}"))
}
