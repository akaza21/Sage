//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use gpui::{App, Context, Entity, PathPromptOptions};
use sage_domain::resource::ResourceRef;

use super::{MAX_DONE_CHATS, RightPaneLens, WorkbenchState};

/// Opens a native folder picker and registers the chosen directory as a Sage project.
pub fn prompt_open_project_folder(state: Entity<WorkbenchState>, cx: &mut App) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open project folder".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(result) = receiver.await else {
            return;
        };
        match result {
            Ok(Some(paths)) => {
                if let Some(folder) = paths.into_iter().next() {
                    cx.update(|cx| {
                        state.update(cx, |s, cx| {
                            let attach_private = s
                                .is_active_project_private()
                                .then(|| s.active_chat_id.clone())
                                .flatten()
                                .filter(|cid| {
                                    s.chat_pages
                                        .get(cid)
                                        .is_none_or(|l| l.page.sessions.as_slice().is_empty())
                                });
                            match s.runtime.create_project(&folder) {
                                Ok(snap) => {
                                    let new_pid = snap.project.as_ref().map(|p| p.id.clone());
                                    if let (Some(cid), Some(pid)) =
                                        (attach_private, new_pid.as_deref())
                                    {
                                        let _ = s.runtime.set_private_chat_project(&cid, Some(pid));
                                        s.reload_bootstrap_selecting(Some(cid));
                                    } else {
                                        s.active_chat_id = None;
                                        s.reload_bootstrap();
                                    }
                                    if let Some(pid) = new_pid {
                                        s.refresh_active_repositories_async(pid, cx);
                                    }
                                    s.push_toast(format!("Opened {}", folder.display()), false);
                                }
                                Err(err) => {
                                    s.push_toast(format!("Open folder failed: {err}"), true);
                                }
                            }
                            cx.notify();
                        });
                    });
                }
            }
            Ok(None) => {}
            Err(err) => {
                cx.update(|cx| {
                    state.update(cx, |s, cx| {
                        s.push_toast(format!("Open folder failed: {err}"), true);
                        cx.notify();
                    });
                });
            }
        }
    })
    .detach();
}

impl WorkbenchState {
    pub(super) fn reset_per_chat_transients(&mut self, next_chat_id: &str) {
        if self
            .active_subagent
            .as_ref()
            .is_some_and(|sub| sub.parent_chat_id != next_chat_id)
        {
            self.active_subagent = None;
        }
        if self
            .return_thread
            .as_ref()
            .is_some_and(|ret| ret.target_chat_id != next_chat_id)
        {
            self.return_thread = None;
        }
        if self.overview_terminals_chat_id.as_deref() != Some(next_chat_id) {
            self.overview_terminals.clear();
            self.overview_terminals_chat_id = None;
        }
    }

    pub fn select_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.reset_per_chat_transients(&chat_id);
        if self.active_chat_id.as_deref() != Some(chat_id.as_str()) {
            if self.nav_cursor + 1 < self.nav_history.len() {
                self.nav_history.truncate(self.nav_cursor + 1);
            }
            self.nav_history.push(chat_id.clone());
            if self.nav_history.len() > 64 {
                self.nav_history.remove(0);
            }
            self.nav_cursor = self.nav_history.len().saturating_sub(1);
        }
        self.apply_chat_focus(chat_id.clone());
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.mark_chat_read(&pid, &chat_id);
        }
        self.drain_queued_prompt_if_idle(&chat_id, cx);
        cx.notify();
    }

    pub fn focus_visible_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if !self.visible_chat_ids().iter().any(|id| id == &chat_id) {
            return;
        }
        if self.active_chat_id.as_deref() == Some(chat_id.as_str()) {
            return;
        }
        self.reset_per_chat_transients(&chat_id);
        self.active_chat_id = Some(chat_id.clone());
        self.sync_active_selection_fields();
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.mark_chat_read(&pid, &chat_id);
        }
        cx.notify();
    }

    pub(super) fn ensure_project_active(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_project_active_selecting(project_id, None, cx)
    }

    pub(super) fn ensure_project_active_selecting(
        &mut self,
        project_id: &str,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id)
        {
            return true;
        }
        match self.runtime.switch_project(project_id) {
            Ok(snap) => {
                self.apply_bootstrap_snapshot(snap, preferred_chat_id);
                if !self.is_active_project_private() {
                    self.refresh_active_repositories_async(project_id.to_owned(), cx);
                }
                true
            }
            Err(err) => {
                self.push_toast(format!("Switch project failed: {err}"), true);
                cx.notify();
                false
            }
        }
    }

    /// Switches to `project_id` first if needed without fabricating a ghost `nav_history[0]`.
    pub fn select_chat_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let switched = self
            .active_project
            .as_ref()
            .is_none_or(|p| p.id != project_id);
        if !self.ensure_project_active_selecting(project_id, Some(chat_id.clone()), cx) {
            return false;
        }
        if switched {
            self.mark_chat_read(project_id, &chat_id);
            self.drain_queued_prompt_if_idle(&chat_id, cx);
            cx.notify();
        } else {
            self.select_chat(chat_id, cx);
        }
        true
    }

    pub fn prune_chat_from_history(&mut self, chat_id: &str) {
        if let Some(pos) = self.nav_history.iter().position(|id| id == chat_id) {
            self.nav_history.retain(|id| id != chat_id);
            if self.nav_history.is_empty() {
                self.nav_cursor = 0;
            } else if pos <= self.nav_cursor {
                self.nav_cursor = self
                    .nav_cursor
                    .saturating_sub(1)
                    .min(self.nav_history.len() - 1);
            } else {
                self.nav_cursor = self.nav_cursor.min(self.nav_history.len() - 1);
            }
        }
        if self
            .active_subagent
            .as_ref()
            .is_some_and(|sub| sub.parent_chat_id == chat_id)
        {
            self.active_subagent = None;
        }
        if self
            .return_thread
            .as_ref()
            .is_some_and(|ret| ret.chat_id == chat_id || ret.target_chat_id == chat_id)
        {
            self.return_thread = None;
        }
        self.clear_review_if_chat(chat_id);
    }

    pub fn can_navigate_back(&self) -> bool {
        self.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
            && self.nav_cursor > 0
            && !self.nav_history.is_empty()
    }

    pub fn can_navigate_forward(&self) -> bool {
        self.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
            && self.nav_cursor + 1 < self.nav_history.len()
    }

    pub fn navigate_back(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate_back() {
            self.nav_cursor -= 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.reset_per_chat_transients(&target);
                self.apply_chat_focus(target.clone());
                if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
                    self.mark_chat_read(&pid, &target);
                }
            }
            cx.notify();
        }
    }

    pub fn navigate_forward(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate_forward() {
            self.nav_cursor += 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.reset_per_chat_transients(&target);
                self.apply_chat_focus(target.clone());
                if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
                    self.mark_chat_read(&pid, &target);
                }
            }
            cx.notify();
        }
    }

    pub fn toggle_done_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let now_done = if self.done_chat_ids.remove(chat_id) {
            false
        } else {
            if self.done_chat_ids.len() >= MAX_DONE_CHATS {
                self.push_toast("Done list limit reached; archive old chats first.", true);
                cx.notify();
                return;
            }
            self.done_chat_ids.insert(chat_id.to_owned());
            true
        };
        if let Err(err) = self.runtime.set_chat_done(chat_id, now_done) {
            self.push_toast(format!("Persist done state failed: {err}"), true);
        }
        cx.notify();
    }

    pub fn purge_chat_ephemeral_state(&mut self, chat_id: &str) {
        self.queued_prompts.remove(chat_id);
        self.pending_sends.remove(chat_id);
        self.chat_selections.remove(chat_id);
        self.composer_attachments.remove(chat_id);
        self.composer_context_chips.remove(chat_id);
        self.restored_drafts.remove(chat_id);
        self.composer_drafts.remove(chat_id);
        self.composer_plan_modes.remove(chat_id);
        self.prune_chat_from_history(chat_id);
        if self.done_chat_ids.remove(chat_id) {
            let _ = self.runtime.set_chat_done(chat_id, false);
        }
    }

    pub fn restore_last_archived(&mut self, cx: &mut Context<Self>) {
        if let Some(undo) = self.undo_archive.take() {
            match self.runtime.restore_chat(&undo.project_id, &undo.chat_id) {
                Ok(()) => {
                    self.reload_bootstrap();
                    self.push_toast(format!("Restored {}", undo.title), false);
                }
                Err(err) => self.push_toast(format!("Restore failed: {err}"), true),
            }
            cx.notify();
        }
    }

    pub fn peek_file_in_right_pane(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.right_pane_file = Some(resource);
        self.open_right_pane_lens(RightPaneLens::File, cx);
    }

    pub(super) fn schedule_rail_refresh(&mut self, cx: &mut Context<Self>) {
        if self.rail_refresh_in_flight {
            return;
        }
        let elapsed = self
            .last_rail_refresh
            .map(|t| t.elapsed())
            .unwrap_or(super::RAIL_REFRESH_MIN_INTERVAL);
        if elapsed >= super::RAIL_REFRESH_MIN_INTERVAL {
            self.rail_refresh_task = None;
            self.refresh_rail_snapshot_async(cx);
        } else if self.rail_refresh_task.is_none() {
            let wait = super::RAIL_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| {
                    state.rail_refresh_task = None;
                    state.refresh_rail_snapshot_async(cx);
                });
            }));
        }
    }

    pub(super) fn refresh_rail_snapshot_async(&mut self, cx: &mut Context<Self>) {
        if self.rail_refresh_in_flight {
            return;
        }
        self.rail_refresh_in_flight = true;
        self.rail_refresh_gen = self.rail_refresh_gen.wrapping_add(1);
        let refresh_gen = self.rail_refresh_gen;
        let rt = self.runtime.clone();
        self.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { rt.bootstrap().ok() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.rail_refresh_task = None;
                state.rail_refresh_in_flight = false;
                if state.rail_refresh_gen != refresh_gen {
                    return;
                }
                if let Some(snap) = snap {
                    state.projects = snap.projects;
                    state.unscoped_chats = snap.unscoped_chats;
                    state.last_rail_refresh = Some(std::time::Instant::now());
                    state.rail_revision = state.rail_revision.wrapping_add(1);
                    cx.notify();
                }
            });
        }));
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        if self.toasts.len() >= super::MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(super::ToastMessage {
            id,
            message: message.into(),
            is_error,
        });
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }
}
