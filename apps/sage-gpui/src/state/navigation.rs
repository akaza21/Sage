//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use std::path::{Path, PathBuf};

use gpui::{App, Context, Entity, PathPromptOptions};
use sage_domain::project::ProjectSummary;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::RemotePath;
use sage_repo_state::RefreshReason;

mod clone_repository;

pub use clone_repository::prompt_clone_folder;

use super::{LoadedChat, RightPaneLens, WorkbenchState, WorkbenchWindowMode};

/// Opens a native folder picker and registers the chosen directory as a Sage project.
pub fn prompt_open_project_folder(state: Entity<WorkbenchState>, cx: &mut App) {
    pick_folder(state, "Open project folder", cx, |state, folder, cx| {
        state.open_new_folder(&folder, cx);
    });
}

pub(super) fn pick_folder(
    state: Entity<WorkbenchState>,
    prompt: &'static str,
    cx: &mut App,
    on_picked: impl FnOnce(&mut WorkbenchState, PathBuf, &mut Context<WorkbenchState>) + 'static,
) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    cx.spawn(async move |cx| {
        let Ok(result) = receiver.await else {
            return;
        };
        match result {
            Ok(Some(paths)) => {
                if let Some(folder) = paths.into_iter().next() {
                    cx.update(|cx| {
                        state.update(cx, |state, cx| on_picked(state, folder, cx));
                    });
                }
            }
            Ok(None) => {}
            Err(err) => {
                cx.update(|cx| {
                    state.update(cx, |s, cx| {
                        s.push_toast(format!("The folder could not be chosen: {err}"), true);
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
        self.sync_open_native_subagents(chat_id);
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
        self.scroll_to_chat_turn(chat_id, turn_id, item_anchor_id, cx);
    }

    pub(crate) fn scroll_to_chat_turn(
        &mut self,
        chat_id: String,
        turn_id: String,
        item_anchor_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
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

    pub(crate) fn open_new_folder(
        &mut self,
        folder: &Path,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let from_surface = self.window_mode == WorkbenchWindowMode::Surface;
        let attach_private = (!from_surface && self.is_active_project_private())
            .then(|| self.active_chat_id.clone())
            .flatten()
            .filter(|cid| {
                self.chat_pages
                    .get(cid)
                    .is_none_or(|l| l.page.sessions.as_slice().is_empty())
            });
        cx.notify();
        let host_id = self.active_host_id();
        let Ok(remote_folder) = RemotePath::new(folder.to_string_lossy().into_owned()) else {
            self.push_toast("Open folder failed: invalid folder path.", true);
            return None;
        };
        if host_id.is_remote() {
            self.spawn_remote_open_folder(
                host_id,
                remote_folder,
                folder.display().to_string(),
                from_surface,
                cx,
            );
            return None;
        }
        let shown = self.active_project.as_ref().map(|p| p.id.clone());
        let snap = match self.runtime.create_project_for_host(host_id, remote_folder) {
            Ok(snap) => snap,
            Err(err) => {
                self.push_toast(format!("Open folder failed: {err}"), true);
                return None;
            }
        };
        let new_pid = snap.project.map(|p| p.id);
        if let (Some(cid), Some(pid)) = (attach_private, new_pid.as_deref()) {
            let _ = self.runtime.set_private_chat_project(&cid, Some(pid));
            self.reload_bootstrap_selecting(Some(cid));
        } else if new_pid != shown {
            self.active_chat_id = None;
            self.reload_bootstrap();
        }
        if from_surface {
            self.choose_new_thread_project(new_pid.as_deref(), cx);
        } else if let Some(pid) = &new_pid {
            self.refresh_repo_state(pid, RefreshReason::ProjectActivated);
        }
        self.push_toast(format!("Opened {}", folder.display()), false);
        new_pid
    }

    pub fn open_project_folder(&mut self, project_id: &str, cx: &mut Context<Self>) {
        if self.ensure_project_active(project_id, cx) {
            self.record_current_nav_entry();
            cx.notify();
        }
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
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            let summary = self
                .all_chat_containers()
                .find(|p| p.id == project_id)
                .map(|p| ProjectSummary {
                    is_internal: false,
                    id: p.id.clone(),
                    name: p.name.clone(),
                    roots: Vec::new(),
                })
                .unwrap_or_else(|| ProjectSummary {
                    is_internal: false,
                    id: project_id.to_owned(),
                    name: project_id.to_owned(),
                    roots: Vec::new(),
                });
            self.active_project = Some(summary);
            if let Some(pref) = preferred_chat_id.clone() {
                self.active_chat_id = Some(pref);
            }
            self.queue_visible_chat_loads();
            self.flush_pending_chat_loads(cx);
            self.spawn_remote_switch_project(host_id, project_id.to_owned(), preferred_chat_id, cx);
            return true;
        }
        match self.runtime.switch_project_for_host(host_id, project_id) {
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
        self.show_done(chat_id, done);
        self.changed_done_by_hand(chat_id);
        if let Err(err) = self.runtime.set_chat_done(chat_id, done) {
            self.push_toast(format!("Persist done state failed: {err}"), true);
        }
        cx.notify();
    }

    pub fn restore_last_archived(&mut self, cx: &mut Context<Self>) {
        if let Some(undo) = self.undo_archive.take() {
            let host_id = self.host_id_for_chat(&undo.chat_id);
            if host_id.is_remote() {
                self.spawn_remote_restore_archived(host_id, undo, cx);
                return;
            }
            match self
                .runtime
                .restore_chat_for_host(host_id, &undo.project_id, &undo.chat_id)
            {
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

    /// Starts harness refresh with one reusable progress toast slot (`P2-6`).
    pub fn start_harness_refresh_with_toast(
        &mut self,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.runtime
            .discover_harnesses_for_host(self.active_host_id(), true);
        if !self.is_in_progress(self.async_refresh.harness_toast_id) {
            let id = self.push_progress_toast(message, cx);
            self.async_refresh.harness_toast_id = Some(id);
        }
    }

    /// Starts manual provider usage refresh with one reusable progress toast slot (`P2-6`).
    pub fn start_quota_refresh_with_toast(&mut self, cx: &mut Context<Self>) {
        self.runtime.probe_quota_for_host(self.active_host_id());
        if !self.is_in_progress(self.async_refresh.quota_toast_id) {
            let id = self.push_progress_toast("Refreshing provider usage…", cx);
            self.async_refresh.quota_toast_id = Some(id);
        }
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
