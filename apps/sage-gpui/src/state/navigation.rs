//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use gpui::{App, Context, Entity, PathPromptOptions};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{AgentChatSplitIntent, reduce_agent_chat_split};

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
                            match s.runtime.create_project(&folder) {
                                Ok(_) => {
                                    s.active_chat_id = None;
                                    s.reload_bootstrap();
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
    pub fn select_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if self
            .active_subagent
            .as_ref()
            .is_some_and(|sub| sub.parent_chat_id != chat_id)
        {
            self.active_subagent = None;
        }
        if self
            .return_thread
            .as_ref()
            .is_some_and(|ret| ret.target_chat_id != chat_id)
        {
            self.return_thread = None;
        }
        if self.overview_terminals_chat_id.as_deref() != Some(chat_id.as_str()) {
            self.overview_terminals.clear();
            self.overview_terminals_chat_id = None;
        }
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
        self.drain_queued_prompt_if_idle(&chat_id, cx);
        cx.notify();
    }

    pub(super) fn ensure_project_active(
        &mut self,
        project_id: &str,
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
            Ok(_) => {
                self.reload_bootstrap();
                true
            }
            Err(err) => {
                self.push_toast(format!("Switch project failed: {err}"), true);
                cx.notify();
                false
            }
        }
    }

    /// Switches to `project_id` first if needed; bails out without opening if switching fails.
    pub fn select_chat_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ensure_project_active(project_id, cx) {
            return false;
        }
        self.select_chat(chat_id, cx);
        true
    }

    /// Switches to `project_id` first if needed; bails out if switching fails.
    pub fn open_chat_to_side_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ensure_project_active(project_id, cx) {
            return false;
        }
        self.open_chat_to_side(chat_id, cx);
        true
    }

    fn apply_chat_focus(&mut self, chat_id: String) {
        if let (Some(project), Some(split)) = (&self.active_project, &self.split_chats) {
            let next = reduce_agent_chat_split(
                &project.id,
                Some(split),
                AgentChatSplitIntent::ReplaceFocused {
                    focused_chat_id: self.active_chat_id.clone(),
                    next_chat_id: chat_id.clone(),
                },
            );
            if next.changed {
                self.split_chats = next.pair;
            }
        }
        self.active_chat_id = Some(chat_id);
        self.reload_visible_chats();
    }

    pub fn can_navigate_back(&self) -> bool {
        self.nav_cursor > 0 && !self.nav_history.is_empty()
    }

    pub fn can_navigate_forward(&self) -> bool {
        self.nav_cursor + 1 < self.nav_history.len()
    }

    pub fn navigate_back(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate_back() {
            self.nav_cursor -= 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.apply_chat_focus(target);
            }
            cx.notify();
        }
    }

    pub fn navigate_forward(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate_forward() {
            self.nav_cursor += 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.apply_chat_focus(target);
            }
            cx.notify();
        }
    }

    pub fn open_chat_to_side(&mut self, target_chat_id: String, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            return;
        };
        let Some(focused) = self.active_chat_id.clone() else {
            self.select_chat(target_chat_id, cx);
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::OpenToSide {
                focused_chat_id: focused,
                target_chat_id,
            },
        );
        if transition.changed {
            self.split_chats = transition.pair.clone();
            if let Some(pair) = transition.pair
                && let Err(err) = self.runtime.settings().set_agent_chat_split(pair)
            {
                self.push_toast(format!("Failed to persist split: {err}"), true);
            }
            self.set_right_pane(self.right_pane_open, false, cx);
            self.reload_visible_chats();
            cx.notify();
        }
    }

    pub fn swap_split_chats(&mut self, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::SwapPanes,
        );
        if transition.changed {
            self.split_chats = transition.pair.clone();
            if let Some(pair) = transition.pair
                && let Err(err) = self.runtime.settings().set_agent_chat_split(pair)
            {
                self.push_toast(format!("Failed to persist split: {err}"), true);
            }
            cx.notify();
        }
    }

    pub fn close_split_slot(&mut self, closing_chat_id: &str, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::CloseSlot {
                closing_chat_id: closing_chat_id.to_owned(),
            },
        );
        if transition.changed {
            self.split_chats = transition.pair;
            if let Err(err) = self.runtime.settings().clear_agent_chat_split(&project.id) {
                self.push_toast(format!("Failed to clear split: {err}"), true);
            }
            if let Some(survivor) = transition.survivor {
                self.active_chat_id = Some(survivor);
            }
            self.reload_visible_chats();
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
        self.composer_attachments.remove(chat_id);
        self.composer_context_chips.remove(chat_id);
        self.restored_drafts.remove(chat_id);
        self.composer_drafts.remove(chat_id);
        self.composer_plan_modes.remove(chat_id);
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
        let elapsed = self
            .last_rail_refresh
            .map(|t| t.elapsed())
            .unwrap_or(super::RAIL_REFRESH_MIN_INTERVAL);
        if elapsed >= super::RAIL_REFRESH_MIN_INTERVAL {
            self.rail_refresh_task = None;
            self.refresh_rail_snapshot();
        } else if self.rail_refresh_task.is_none() {
            let wait = super::RAIL_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| {
                    state.rail_refresh_task = None;
                    state.refresh_rail_snapshot();
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn refresh_rail_snapshot(&mut self) {
        if let Ok(snap) = self.runtime.bootstrap() {
            self.projects = snap.projects;
            self.unscoped_chats = snap.unscoped_chats;
            if !snap.turn_changes.is_empty() {
                self.turn_changes = snap.turn_changes;
            }
            self.last_rail_refresh = Some(std::time::Instant::now());
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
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
