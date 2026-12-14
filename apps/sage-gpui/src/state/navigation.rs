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
        self.ensure_nav_history_seeded();
        self.reset_per_chat_transients(&chat_id);
        let changed = self.active_chat_id.as_deref() != Some(chat_id.as_str());
        self.apply_chat_focus(chat_id.clone());
        if changed {
            self.record_current_nav_entry();
        }
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.mark_chat_read(&pid, &chat_id);
        }
        self.drain_queued_prompt_if_idle(&chat_id, cx);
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
        self.active_chat_id = Some(chat_id.clone());
        self.sync_active_selection_fields();
        self.record_current_nav_entry();
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.mark_chat_read(&pid, &chat_id);
        }
        self.request_composer_focus();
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
        self.peek_file_in_right_pane_at_line(resource, None, cx);
    }

    pub fn peek_file_in_right_pane_at_line(
        &mut self,
        resource: ResourceRef,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.right_pane_file = Some(resource);
        self.right_pane_file_line = line.filter(|&l| l > 0);
        self.open_right_pane_lens(RightPaneLens::File, cx);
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
        self.right_pane_file = None;
        self.right_pane_file_line = None;
        self.pending_right_pane_folder = Some((root_id, rel_path));
        self.open_right_pane_lens(RightPaneLens::File, cx);
    }

    /// Opens a file according to the current window mode (`F1`): in Agent mode opens as a right-pane
    /// tab next to the chat; in Editor mode opens as an Editor tab.
    pub fn open_file_for_current_mode(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.open_file_for_current_mode_at_line(resource, None, cx);
    }

    /// Opens a file at an optional 1-based line number (`A6` / T7).
    pub fn open_file_for_current_mode_at_line(
        &mut self,
        resource: ResourceRef,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        match self.window_mode {
            sage_domain::chat::WorkbenchWindowMode::Agent => {
                self.peek_file_in_right_pane_at_line(resource, line, cx);
            }
            sage_domain::chat::WorkbenchWindowMode::Editor => {
                self.editor_pending_line = line.filter(|&l| l > 0).map(|l| (resource.clone(), l));
                self.open_file_tab(resource, cx);
            }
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
