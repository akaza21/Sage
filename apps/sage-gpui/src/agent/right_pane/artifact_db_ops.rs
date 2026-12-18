//! Right-pane reactive workbench observer, Artifacts lens sync, and off-thread
//! `artifacts.db` annotation persistence (`add`, `resolve`, `delete`).

use gpui::{Context, Entity, Window};
use sage_core::artifacts::CreateAnnotationInput;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::chat_pane::annotations::AnnotationItem;
use crate::runtime::BackendRuntime;
use crate::state::{RightPaneLens, WorkbenchState};

use super::AgentRightPane;
use super::artifacts::suggest_artifact_path;
use super::header_model::resolve_artifact_update_focus;
use crate::ui::toast;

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
            self.html_live = None;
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
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        let input = CreateAnnotationInput {
            id: item.id.clone(),
            project_id,
            chat_id,
            artifact_id: item.target_id.clone(),
            version: Some(i64::from(version.max(1))),
            quote: item.quote.clone(),
            anchor: item.anchor.clone(),
            comment: item.comment.clone(),
            now_ms: item.created_at_ms,
        };
        self.artifact_annotations.persist_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { runtime.add_artifact_annotation(&input) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.artifact_annotations.persist_task = None;
                if let Err(err) = res {
                    let msg = format!("Failed to persist comment: {err}");
                    toast(&pane.state, msg, true, cx);
                }
            });
        }));
    }

    pub(super) fn persist_resolve_annotations_async(
        &mut self,
        artifact_id: String,
        updates: Vec<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, chat_id, runtime)) = (!updates.is_empty())
            .then(|| self.active_db_context(cx))
            .flatten()
        else {
            return;
        };
        self.artifact_annotations.persist_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    for (ann_id, resolved) in updates {
                        let _ = runtime.resolve_artifact_annotation(
                            &project_id,
                            &chat_id,
                            &artifact_id,
                            &ann_id,
                            resolved,
                        );
                    }
                })
                .await;
            let _ = this.update(cx, |pane, _| pane.artifact_annotations.persist_task = None);
        }));
    }

    pub(super) fn persist_delete_annotation_async(
        &mut self,
        artifact_id: String,
        annotation_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        self.artifact_annotations.persist_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = runtime.delete_artifact_annotation(
                        &project_id,
                        &chat_id,
                        &artifact_id,
                        &annotation_id,
                    );
                })
                .await;
            let _ = this.update(cx, |pane, _| pane.artifact_annotations.persist_task = None);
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
