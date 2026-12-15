//! Coalesced background refresh tasks for sidebar snapshots and streaming chat projections.

use std::time::Instant;

use gpui::{Context, Task};
use sage_acp_protocol::lifecycle::TurnState;

use super::{CHAT_PAGE_REFRESH_MIN_INTERVAL, RAIL_REFRESH_MIN_INTERVAL, WorkbenchState};

/// State-owned active-chat artifact catalog cache (`X8`), shared by Overview and Artifacts.
#[derive(Default)]
pub(crate) struct OverviewArtifactsState {
    pub db: Option<(
        String,
        String,
        u64,
        Vec<crate::agent::artifact_surface::ChatArtifact>,
    )>,
    pub older: Option<(
        String,
        String,
        Vec<crate::agent::artifact_surface::ChatArtifact>,
    )>,
    pub requested: Option<(String, String, u64)>,
    pub task: Option<Task<()>>,
}

impl WorkbenchState {
    pub(super) fn reload_visible_chat_from_projection(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let was_running = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some());
        self.reload_chat_page(project_id, chat_id);
        self.async_refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        let now_running = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some());
        self.reconcile_pending_send_for_chat(chat_id);
        if was_running && !now_running {
            self.mark_chat_read(project_id, chat_id);
            if !self.is_active_project_private() {
                self.refresh_active_repositories_async(project_id.to_owned(), cx);
            }
            let ended_ok = self.chat_pages.get(chat_id).is_some_and(|l| {
                l.page
                    .turns
                    .as_slice()
                    .first()
                    .is_none_or(|t| t.state == TurnState::Completed)
            });
            if ended_ok {
                self.drain_queued_prompt_if_idle(chat_id, cx);
            }
        }
    }

    pub(super) fn schedule_visible_chat_reload(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let elapsed = self
            .async_refresh
            .last_chat_page_refresh
            .get(&chat_id)
            .map(Instant::elapsed)
            .unwrap_or(CHAT_PAGE_REFRESH_MIN_INTERVAL);
        let immediate = elapsed >= CHAT_PAGE_REFRESH_MIN_INTERVAL
            || self.pending_send_turns.contains_key(&chat_id);
        if immediate {
            self.async_refresh
                .pending_chat_page_reloads
                .remove(&chat_id);
            self.reload_visible_chat_from_projection(&project_id, &chat_id, cx);
            return;
        }
        self.async_refresh
            .pending_chat_page_reloads
            .insert(chat_id, project_id);
        if self.async_refresh.chat_page_reload_task.is_none() {
            let wait = CHAT_PAGE_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.async_refresh.chat_page_reload_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |s, cx| {
                    s.async_refresh.chat_page_reload_task = None;
                    let pending: Vec<(String, String)> =
                        s.async_refresh.pending_chat_page_reloads.drain().collect();
                    let active_pid = s.active_project.as_ref().map(|p| p.id.clone());
                    let visible = s.visible_chat_ids();
                    let mut reloaded = false;
                    for (cid, pid) in pending {
                        if active_pid.as_deref() == Some(pid.as_str())
                            && visible.iter().any(|v| v == &cid)
                        {
                            s.reload_visible_chat_from_projection(&pid, &cid, cx);
                            reloaded = true;
                        }
                    }
                    if reloaded {
                        s.projection_revision = s.projection_revision.wrapping_add(1);
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn schedule_rail_refresh(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
            return;
        }
        let elapsed = self
            .async_refresh
            .last_rail_refresh
            .map(|t| t.elapsed())
            .unwrap_or(RAIL_REFRESH_MIN_INTERVAL);
        if elapsed >= RAIL_REFRESH_MIN_INTERVAL {
            self.async_refresh.rail_refresh_task = None;
            self.refresh_rail_snapshot_async(cx);
        } else if self.async_refresh.rail_refresh_task.is_none() {
            let wait = RAIL_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.async_refresh.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| {
                    state.async_refresh.rail_refresh_task = None;
                    state.refresh_rail_snapshot_async(cx);
                });
            }));
        }
    }

    pub(super) fn refresh_rail_snapshot_async(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
            return;
        }
        self.async_refresh.rail_refresh_in_flight = true;
        self.async_refresh.rail_refresh_gen = self.async_refresh.rail_refresh_gen.wrapping_add(1);
        let refresh_gen = self.async_refresh.rail_refresh_gen;
        let rt = self.runtime.clone();
        self.async_refresh.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { rt.bootstrap().ok() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.async_refresh.rail_refresh_task = None;
                state.async_refresh.rail_refresh_in_flight = false;
                if state.async_refresh.rail_refresh_gen != refresh_gen {
                    return;
                }
                if let Some(snap) = snap {
                    state.projects = snap.projects;
                    state.unscoped_chats = snap.unscoped_chats;
                    state.async_refresh.last_rail_refresh = Some(Instant::now());
                    state.rail_revision = state.rail_revision.wrapping_add(1);
                    cx.notify();
                }
            });
        }));
    }
}
