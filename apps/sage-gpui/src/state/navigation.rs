//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use gpui::{App, Context, Entity, PathPromptOptions};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_repo_state::RefreshReason;

use super::{LoadedChat, MAX_DONE_CHATS, RightPaneLens, WorkbenchState};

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
                            let from_surface = s.window_mode == WorkbenchWindowMode::Surface;
                            let attach_private = (!from_surface && s.is_active_project_private())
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
                                    if from_surface {
                                        s.choose_new_thread_project(new_pid.as_deref(), cx);
                                    } else if let Some(pid) = new_pid {
                                        s.refresh_repo_state(&pid, RefreshReason::ProjectActivated);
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
    pub(super) fn apply_loaded_chat_page(
        &mut self,
        chat_id: &str,
        page: sage_acp_store::AcpChatPage,
    ) {
        self.link_chat_pull_requests(chat_id, &page);
        if let Some(entry) = self.chat_pages.get_mut(chat_id) {
            entry.view = entry.cache.apply_page(&page).clone();
            entry.page = page;
        } else {
            let mut cache = sage_ui_model::ChatViewModelCache::new();
            let view = cache.apply_page(&page).clone();
            self.chat_pages
                .insert(chat_id.to_owned(), LoadedChat { page, cache, view });
        }
        self.seed_chat_selection_from_page(chat_id);
        self.sync_editor_review_for_chat(chat_id, false);
    }

    pub(super) fn reset_per_chat_transients(&mut self, next_chat_id: &str) {
        if self
            .subagent_stack
            .first()
            .is_some_and(|sub| sub.parent_chat_id != next_chat_id)
        {
            self.subagent_stack.clear();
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
        if self
            .right_pane_diff_turn_id
            .as_ref()
            .is_some_and(|(cid, _)| cid != next_chat_id)
        {
            self.right_pane_diff_turn_id = None;
        }
    }

    pub fn jump_to_chat_turn(
        &mut self,
        chat_id: String,
        turn_id: String,
        item_anchor_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
        if self.active_chat_id.as_deref() != Some(chat_id.as_str()) {
            self.apply_chat_focus(chat_id.clone(), cx);
        }
        self.pending_scroll_to_turn = Some(super::PendingChatJump {
            chat_id,
            turn_id,
            item_anchor_id,
        });
        cx.notify();
    }

    pub fn select_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.ensure_nav_history_seeded();
        self.reset_per_chat_transients(&chat_id);
        let changed = self.active_chat_id.as_deref() != Some(chat_id.as_str());
        self.apply_chat_focus(chat_id.clone(), cx);
        if changed {
            self.record_current_nav_entry();
        }
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.mark_chat_read(&pid, &chat_id);
        }
        self.drain_queued_prompt_if_idle(&chat_id, cx);
        self.sync_overview_db_artifacts_async(cx);
        self.request_composer_focus();
        cx.notify();
    }

    pub fn focus_visible_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if !self.visible_chat_ids().iter().any(|id| id == &chat_id)
            || self.active_chat_id.as_deref() == Some(chat_id.as_str())
        {
            return;
        }
        self.ensure_nav_history_seeded();
        self.reset_per_chat_transients(&chat_id);
        let prev = self.active_chat_id.clone();
        self.active_chat_id = Some(chat_id.clone());
        self.sync_right_pane_tabs_for_chat(prev.as_deref(), Some(&chat_id));
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.runtime.persist_active_chat_id(&pid, &chat_id);
        }
        self.sync_active_selection_fields();
        self.record_current_nav_entry();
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
                self.flush_pending_chat_loads(cx);
                if !self.is_active_project_private() {
                    self.refresh_repo_state(project_id, RefreshReason::ProjectActivated);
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

    /// Switches to `project_id` first if needed while recording cross-project navigation history.
    pub fn select_chat_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_nav_history_seeded();
        let switched = self
            .active_project
            .as_ref()
            .is_none_or(|p| p.id != project_id);
        if !self.ensure_project_active_selecting(project_id, Some(chat_id.clone()), cx) {
            return false;
        }
        if switched {
            self.record_current_nav_entry();
            self.mark_chat_read(project_id, &chat_id);
            self.drain_queued_prompt_if_idle(&chat_id, cx);
            self.request_composer_focus();
            cx.notify();
        } else {
            self.select_chat(chat_id, cx);
        }
        true
    }

    pub fn set_done(&mut self, chat_id: &str, done: bool, cx: &mut Context<Self>) {
        let full = self.done_chat_ids.len() >= MAX_DONE_CHATS;
        if done && full && !self.done_chat_ids.contains(chat_id) {
            self.push_toast("Done list limit reached; archive old chats first.", true);
        } else {
            if done {
                self.done_chat_ids.insert(chat_id.to_owned());
            } else {
                self.done_chat_ids.remove(chat_id);
            }
            if let Err(err) = self.runtime.set_chat_done(chat_id, done) {
                self.push_toast(format!("Persist done state failed: {err}"), true);
            }
        }
        cx.notify();
    }

    pub fn purge_chat_ephemeral_state(&mut self, chat_id: &str, cx: &mut gpui::App) {
        self.queued_prompts.remove(chat_id);
        self.pending_sends.remove(chat_id);
        self.chat_selections.remove(chat_id);
        self.composer_attachments.remove(chat_id);
        for mut chip in self
            .composer_context_chips
            .remove(chat_id)
            .into_iter()
            .flatten()
        {
            super::composer_chips::drop_chip_thumbnails(&mut chip, cx);
        }
        self.restored_drafts.remove(chat_id);
        self.composer_drafts.remove(chat_id);
        self.composer_plan_modes.remove(chat_id);
        self.html_thumb_cache.purge_chat(chat_id, cx);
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

    /// Opens a file's diff in the Agent right-pane Changes tab without leaving Agent mode (`S-141`).
    pub fn open_diff_in_right_pane(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.pending_right_pane_diff = Some(resource);
        self.open_right_pane_lens(RightPaneLens::Changes, cx);
    }

    /// Opens the right-pane Files tree expanded to `rel_path` (`S-117`).
    pub fn open_folder_in_right_pane(
        &mut self,
        root_id: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        self.pending_right_pane_folder = Some((root_id, rel_path));
        self.open_right_pane_lens(RightPaneLens::Files, cx);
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
            in_progress: false,
        });
    }

    /// Pushes a persistent progress toast that stays visible until `finish_progress_toast` (`D4`).
    pub fn push_progress_toast(
        &mut self,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        if self.toasts.len() >= super::MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(super::ToastMessage {
            id,
            message: message.into(),
            is_error: false,
            in_progress: true,
        });
        cx.notify();
        id
    }

    /// Starts harness refresh with one reusable progress toast slot (`P2-6`).
    pub fn start_harness_refresh_with_toast(
        &mut self,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.runtime.spawn_refresh_harnesses_and_caches();
        let active_exists = self
            .harness_refresh_toast_id
            .is_some_and(|id| self.toasts.iter().any(|t| t.id == id && t.in_progress));
        if !active_exists {
            let id = self.push_progress_toast(message, cx);
            self.harness_refresh_toast_id = Some(id);
        }
    }

    /// Starts manual provider usage refresh with one reusable progress toast slot (`P2-6`).
    pub fn start_quota_refresh_with_toast(&mut self, cx: &mut Context<Self>) {
        self.runtime.spawn_quota_probe();
        let active_exists = self
            .quota_refresh_toast_id
            .is_some_and(|id| self.toasts.iter().any(|t| t.id == id && t.in_progress));
        if !active_exists {
            let id = self.push_progress_toast("Refreshing provider usage…", cx);
            self.quota_refresh_toast_id = Some(id);
        }
    }

    /// Completes an in-progress toast, converting it into a normal auto-dismissing toast (`D4`).
    pub fn finish_progress_toast(
        &mut self,
        id: u64,
        message: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
            t.message = message.into();
            t.is_error = is_error;
            t.in_progress = false;
        } else {
            self.push_toast(message, is_error);
        }
        cx.notify();
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }

    pub fn set_transcript_display(
        &mut self,
        prefs: sage_workbench_store::TranscriptDisplayPrefs,
        cx: &mut Context<Self>,
    ) {
        match self.runtime.settings().set_transcript_display_prefs(prefs) {
            Ok(saved) => self.transcript_display = saved,
            Err(err) => self.push_toast(
                format!("Failed to save transcript display setting: {err}"),
                true,
            ),
        }
        cx.notify();
    }

    pub fn set_harness_enabled(
        &mut self,
        harness_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> sage_core::error::AppResult<Vec<String>> {
        let disabled = self
            .runtime
            .settings()
            .set_harness_enabled(harness_id, enabled)?;
        self.disabled_harnesses = disabled.clone();
        cx.notify();
        Ok(disabled)
    }
}
