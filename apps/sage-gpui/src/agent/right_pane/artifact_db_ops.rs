//! Right-pane reactive workbench observer, Artifacts lens sync, and off-thread
//! `artifacts.db` annotation persistence (`add`, `resolve`, `delete`).

use gpui::{Context, Entity, Window};
use sage_core::artifacts::CreateAnnotationInput;

use crate::agent::chat_pane::annotations::AnnotationItem;
use crate::runtime::BackendRuntime;
use crate::state::{RightPaneLens, WorkbenchState};

use super::AgentRightPane;
use super::artifacts::suggest_artifact_path;

impl AgentRightPane {
    pub(super) fn on_workbench_state_changed(
        &mut self,
        state: &Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pending, preview_visible, preview_tab_open, sync_artifacts) =
            state.update(cx, |s, _| {
                let pending = s.pending_preview_url.take();
                let tab_open = s.right_pane_tabs.contains(&RightPaneLens::Preview)
                    || s.right_pane_lens == RightPaneLens::Preview;
                let visible = pending.is_some()
                    || (s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                        && s.right_pane_open
                        && s.right_pane_lens == RightPaneLens::Preview);
                let sync_art = matches!(
                    s.right_pane_lens,
                    RightPaneLens::Artifacts | RightPaneLens::NewTab
                );
                (pending, visible, tab_open, sync_art)
            });
        if sync_artifacts {
            self.sync_db_artifacts_async(cx);
        }
        if let Some(url) = pending {
            self.cancel_browser_idle_sleep();
            self.open_preview_url(url, window, cx);
        } else if preview_visible {
            self.cancel_browser_idle_sleep();
            if let Some(browser) = &self.browser {
                browser.update(cx, |b, cx| b.set_visible(true, cx));
            }
        } else if !preview_tab_open {
            self.browser_idle_task = None;
            self.browser = None;
        } else if let Some(browser) = &self.browser {
            browser.update(cx, |b, cx| b.set_visible(false, cx));
            self.schedule_browser_idle_sleep(cx);
        }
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
                    pane.artifact_toast(format!("Failed to persist comment: {err}"), true, cx);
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
