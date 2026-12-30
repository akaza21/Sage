//! Chat navigation, Back/Forward history, cross-project selection, 2-chat split reducer,
//! and Done/Undo archive transitions.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context, Entity};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemotePath};

mod clone_repository;
mod project_switch;
mod remote_folders;
mod remote_ops;

pub use clone_repository::prompt_clone_folder;
pub use remote_folders::{prompt_add_project_root, prompt_open_project_folder};
pub(in crate::state) use remote_ops::RemoteProjectOpQueue;

use crate::native_dialog::ask_for_path;

use super::{LoadedChat, RightPaneLens, WorkbenchState};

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
        self.apply_loaded_chat_page_measured(
            chat_id,
            page,
            sage_acp_store::PageSizeCache::default(),
        );
    }

    pub(super) fn apply_loaded_chat_page_measured(
        &mut self,
        chat_id: &str,
        page: sage_acp_store::AcpChatPage,
        sizes: sage_acp_store::PageSizeCache,
    ) {
        self.link_chat_pull_requests(chat_id, &page);
        self.keep_artifacts_leaving_the_page(chat_id, &page);
        if let Some(entry) = self.chat_pages.get_mut(chat_id) {
            entry.view = entry.cache.apply_page_shared(&page);
            entry.page = Arc::new(page);
            entry.sizes = Arc::new(sizes);
        } else {
            self.chat_pages
                .insert(chat_id.to_owned(), LoadedChat::from_measured(page, sizes));
        }
        self.projection_revision = self.projection_revision.wrapping_add(1);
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
                self.push_toast("Could not open the folder: invalid folder path.", true);
                cx.notify();
                return;
            };
            self.spawn_remote_open_folder(
                host_id,
                remote_folder,
                folder.display().to_string(),
                from_surface,
                false,
                cx,
            );
            return;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.async_refresh.local_project_switch_gen =
            self.async_refresh.local_project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let local_gen = self.async_refresh.local_project_switch_gen;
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
                if state.active_host_id() != HostId::Local {
                    if state.async_refresh.local_project_switch_gen == local_gen
                        && let Ok(Some((snap, _))) = result
                    {
                        state.store_background_bootstrap_snapshot(HostId::Local, snap);
                        state.ensure_thread_list(cx);
                        cx.notify();
                    }
                    return;
                }
                if state.project_switch_gen == generation {
                    if let Some(res) = result.transpose() {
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
                } else if state.async_refresh.local_project_switch_gen == local_gen
                    && let Ok(Some((snap, _))) = result
                {
                    state.apply_bootstrap_snapshot_with_cx(snap, None, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_folder_on(
        &mut self,
        host_id: HostId,
        folder: &Path,
        new_thread: bool,
        cx: &mut Context<Self>,
    ) {
        if host_id.is_remote() {
            match RemotePath::new(folder.to_string_lossy()) {
                Ok(folder) => self.open_remote_folder_path(host_id, folder, new_thread, cx),
                Err(error) => self.push_toast(format!("Could not open the folder: {error}"), true),
            }
            cx.notify();
            return;
        }
        if self.active_host_id() != host_id {
            self.switch_host(host_id, cx);
        }
        if let Some(project_id) = self.open_new_folder(folder, cx)
            && new_thread
        {
            self.create_chat_in_project(&project_id, cx);
        }
    }

    fn open_new_folder(&mut self, folder: &Path, cx: &mut Context<Self>) -> Option<String> {
        let (from_surface, attach_private, shown) = self.open_folder_context();
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.async_refresh.local_project_switch_gen =
            self.async_refresh.local_project_switch_gen.wrapping_add(1);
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

    pub fn set_done(&mut self, chat_id: &str, done: bool, cx: &mut Context<Self>) {
        self.show_done(chat_id, done);
        self.changed_done_by_hand(chat_id);
        if let Err(err) = self.runtime.set_chat_done(chat_id, done) {
            self.push_toast(
                format!("Could not save which threads are done: {err}"),
                true,
            );
        }
        cx.notify();
    }

    pub fn restore_last_archived(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo_archive.take() else {
            return;
        };
        if undo.host_id.is_remote() {
            self.spawn_remote_restore_archived(undo, cx);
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
                        if state.active_host_id() != HostId::Local {
                            if !switch_in_flight {
                                state.store_background_bootstrap_snapshot(HostId::Local, snap);
                            } else {
                                state.hosts.workspaces.entry_mut(HostId::Local).rail_dirty = true;
                            }
                            state.ensure_thread_list(cx);
                        } else if !switch_in_flight {
                            if started_during_switch || state.project_switch_gen != switch_gen {
                                state.reload_bootstrap_async(None, cx);
                            } else {
                                state.apply_bootstrap_snapshot_with_cx(snap, None, cx);
                            }
                        }
                        state.push_toast(format!("Restored {title}"), false);
                    }
                    Err(err) => state.push_toast(
                        format!("Could not restore the thread: {}", err.public_message()),
                        true,
                    ),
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
            .refresh_harnesses_on_host(self.active_host_id());
        self.show_harness_refresh(message, cx);
    }

    pub fn is_rechecking_harnesses(&self) -> bool {
        self.async_refresh.is_rechecking_harnesses
    }

    /// Looks again for the agents installed on this computer.
    pub fn recheck_harnesses(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.async_refresh.is_rechecking_harnesses, true) {
            return;
        }
        self.runtime.spawn_refresh_harnesses_and_caches();
        self.show_harness_refresh("Refreshing harness discovery and caches…", cx);
    }

    pub(super) fn finish_harness_refresh(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.async_refresh.is_rechecking_harnesses = false;
        let id = self.async_refresh.harness_toast_id.take();
        self.finish_tracked_refresh_toast(id, "Harnesses updated.", error, cx);
        cx.notify();
    }

    fn show_harness_refresh(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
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
