//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context, Entity};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::RemotePath;
use sage_repo_state::RefreshReason;

mod clone_repository;
mod project_switch;
mod remote_folders;

pub use clone_repository::prompt_clone_folder;
pub use remote_folders::{prompt_add_project_root, prompt_open_project_folder};

use crate::native_dialog::ask_for_path;

use super::{LoadedChat, RightPaneLens, WorkbenchState, WorkbenchWindowMode};

pub(super) fn pick_folder(
    state: Entity<WorkbenchState>,
    prompt: &'static str,
    cx: &mut App,
    on_picked: impl FnOnce(&mut WorkbenchState, PathBuf, &mut Context<WorkbenchState>) + 'static,
) {
    let picked = ask_for_path(true, prompt.into(), cx);
    cx.spawn(async move |cx| {
        let picked = picked.await;
        cx.update(|cx| {
            state.update(cx, |state, cx| match picked {
                Ok(Some(folder)) => on_picked(state, folder, cx),
                Ok(None) => {}
                Err(err) => {
                    state.push_toast(format!("The folder could not be chosen: {err}"), true);
                    cx.notify();
                }
            });
        });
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
        self.keep_artifacts_leaving_the_page(chat_id, &page);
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
        self.active_chat_id = Some(chat_id.clone());
        self.sync_right_pane_tabs();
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

    pub fn open_new_folder_async(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let (from_surface, attach_private, shown) = self.open_folder_context();
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            let Ok(remote_folder) = RemotePath::new(folder.to_string_lossy().into_owned()) else {
                self.push_toast("Open folder failed: invalid folder path.", true);
                cx.notify();
                return;
            };
            self.spawn_remote_open_folder(
                host_id,
                remote_folder,
                folder.display().to_string(),
                from_surface,
                cx,
            );
            return;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let rt = self.runtime.clone();
        let ticket = Arc::new(rt.begin_project_switch());
        let ticket_bg = Arc::clone(&ticket);
        let attach = attach_private.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _keep_in_flight = ticket;
            let folder_bg = folder.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    rt.open_folder_if_current(&folder_bg, attach.as_deref(), &ticket_bg)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.project_switch_gen == generation
                    && let Some(res) = result.transpose()
                {
                    state.finish_open_new_folder(
                        &folder,
                        from_surface,
                        attach_private,
                        shown.as_deref(),
                        res,
                        cx,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_new_folder(
        &mut self,
        folder: &Path,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let (from_surface, attach_private, shown) = self.open_folder_context();
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            let Ok(remote_folder) = RemotePath::new(folder.to_string_lossy().into_owned()) else {
                self.push_toast("Open folder failed: invalid folder path.", true);
                cx.notify();
                return None;
            };
            self.spawn_remote_open_folder(
                host_id,
                remote_folder,
                folder.display().to_string(),
                from_surface,
                cx,
            );
            return None;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        cx.notify();
        let ticket = self.runtime.begin_project_switch();
        let result = self
            .runtime
            .open_folder_if_current(folder, attach_private.as_deref(), &ticket)
            .transpose()?;
        self.finish_open_new_folder(
            folder,
            from_surface,
            attach_private,
            shown.as_deref(),
            result,
            cx,
        )
    }

    fn open_folder_context(&self) -> (bool, Option<String>, Option<String>) {
        let from_surface = self.window_mode == WorkbenchWindowMode::Surface;
        let attach_private = (!from_surface && self.is_active_project_private())
            .then(|| self.active_chat_id.clone())
            .flatten()
            .filter(|cid| {
                self.chat_pages
                    .get(cid)
                    .is_none_or(|l| l.page.sessions.as_slice().is_empty())
            });
        (
            from_surface,
            attach_private,
            self.active_project.as_ref().map(|p| p.id.clone()),
        )
    }

    fn finish_open_new_folder(
        &mut self,
        folder: &Path,
        from_surface: bool,
        attach_private: Option<String>,
        shown: Option<&str>,
        result: sage_core::error::AppResult<(
            sage_domain::project::BootstrapSnapshot,
            Option<String>,
        )>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let (snap, new_pid) = match result {
            Ok(res) => res,
            Err(err) => {
                self.push_toast(format!("Open folder failed: {err}"), true);
                return None;
            }
        };
        if let (Some(cid), Some(_)) = (attach_private, new_pid.as_deref()) {
            self.apply_bootstrap_snapshot_with_cx(snap, Some(cid), cx);
        } else if new_pid.as_deref() != shown {
            self.active_chat_id = None;
            self.apply_bootstrap_snapshot_with_cx(snap, None, cx);
        }
        if from_surface {
            self.choose_new_thread_project(new_pid.as_deref(), cx);
        } else if let Some(pid) = &new_pid {
            self.refresh_repo_state(pid, RefreshReason::ProjectActivated);
        }
        self.push_toast(format!("Opened {}", folder.display()), false);
        new_pid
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
        let Some(undo) = self.undo_archive.take() else {
            return;
        };
        let host_id = self.host_id_for_chat(&undo.chat_id);
        if host_id.is_remote() {
            self.spawn_remote_restore_archived(host_id, undo, cx);
            return;
        }
        let restore_gen = self.next_archive_restore_gen();
        let switch_gen = self.project_switch_gen;
        let started_during_switch = self.runtime.has_project_switch_in_flight();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    rt.restore_chat(&undo.project_id, &undo.chat_id)?;
                    rt.bootstrap().map(|snap| (snap, undo.title))
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.current_archive_restore_gen() != restore_gen {
                    return;
                }
                match res {
                    Ok((snap, title)) => {
                        let switch_in_flight = state.runtime.has_project_switch_in_flight();
                        if !switch_in_flight {
                            if started_during_switch || state.project_switch_gen != switch_gen {
                                state.reload_bootstrap_async(None, cx);
                            } else {
                                state.apply_bootstrap_snapshot_with_cx(snap, None, cx);
                            }
                        }
                        state.push_toast(format!("Restored {title}"), false);
                    }
                    Err(err) => {
                        state.push_toast(format!("Restore failed. {}", err.public_message()), true)
                    }
                }
                cx.notify();
            });
        })
        .detach();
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

    fn next_archive_restore_gen(&mut self) -> u64 {
        self.async_refresh.archive_restore_gen =
            self.async_refresh.archive_restore_gen.wrapping_add(1);
        self.async_refresh.archive_restore_gen
    }

    fn current_archive_restore_gen(&self) -> u64 {
        self.async_refresh.archive_restore_gen
    }
}
