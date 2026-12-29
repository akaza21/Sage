//! Project and chat lifecycle operations, plus bounded workspace path classification.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::MutexGuard;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::load_chat_statuses;
use sage_core::error::{AppError, AppResult, refuse};
use sage_domain::chat::{ChatLifecycleRequest, MoveChatRequest, PinChatRequest, RenameChatRequest};
use sage_domain::project::{BootstrapSnapshot, ProjectSummary, ProjectSwitchRequest};
use sage_ui_model::{ChatRailStatusViewModel, project_chat_status};
use sage_workbench_store::{
    ArchivedChatDeleteStore, ArchivedThreadChat, ChatArchiveStore, ChatCreateStore,
    ProjectCreateStore, ProjectRegistryStore, WorkbenchStore, is_archived_chat,
};

use crate::acp_fork::HeldSends;
use crate::git_worktrees::folder_key;
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub fn load_rail_statuses(
        &self,
        chats: impl IntoIterator<Item = (String, Vec<SageChatId>)>,
    ) -> HashMap<String, Option<ChatRailStatusViewModel>> {
        chats
            .into_iter()
            .filter_map(|(project, ids)| {
                let project = SageProjectId::parse(&project).ok()?;
                load_chat_statuses(self.database(), project, ids).ok()
            })
            .flatten()
            .map(|status| {
                let view = project_chat_status(status);
                let started = view.status.latest_turn.is_some();
                (
                    view.status.chat_id.as_str().to_owned(),
                    started.then_some(view.rail),
                )
            })
            .collect()
    }

    pub fn sync_active_project_to_acp(&self) {
        while let Ok(Some(active)) = self.database().active_project_id() {
            let mut guard = self
                .inner
                .last_acp_project_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.as_deref() == Some(active.as_str()) {
                return;
            }
            let Ok(pid) = SageProjectId::parse(&active) else {
                return;
            };
            if self.inner.acp.project_switched(&pid).is_err() {
                return;
            }
            self.inner.acp.acknowledge_projection_bootstrap();
            *guard = Some(active);
        }
    }

    pub fn set_shown_chats(&self, chat_ids: impl IntoIterator<Item = String>) {
        let parsed = chat_ids
            .into_iter()
            .filter_map(|id| SageChatId::parse(id).ok());
        self.inner.acp.set_shown_chats(parsed);
    }

    pub fn set_client_shown_chats(
        &self,
        client_id: &str,
        chat_ids: impl IntoIterator<Item = String>,
    ) {
        self.connect_client(client_id);
        let valid: Vec<String> = chat_ids
            .into_iter()
            .filter(|id| SageChatId::parse(id.as_str()).is_ok())
            .collect();
        sage_acp_core::visibility::set_client_shown_chat_ids(client_id, valid);
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        let mut snapshot = self
            .database()
            .project_snapshot_with_catalog(self.guest_project(), &self.inner.harnesses)?;
        self.list_archived_threads(&mut snapshot)?;
        self.mark_deleted_worktrees(&mut snapshot.projects)?;
        Ok(snapshot)
    }

    pub fn project_summary(&self, project_id: &str) -> AppResult<ProjectSummary> {
        self.database().project_summary(project_id)
    }

    pub fn add_project_root(&self, project_id: &str, folder: &Path) -> AppResult<ProjectSummary> {
        let is_open_there = self.guest_project().as_deref() == Some(project_id);
        self.database().add_root(project_id, folder, !is_open_there)
    }

    pub fn create_project(&self, folder: &Path) -> AppResult<BootstrapSnapshot> {
        if let Some(project_id) = self.project_of_folder(folder)? {
            self.settings().forget_deleted_worktree(&project_id)?;
            return self.switch_project(&project_id);
        }
        self.change_projects(|database| database.create_project_from_root(folder))?;
        self.bootstrap()
    }

    pub fn project_of_folder(&self, folder: &Path) -> AppResult<Option<String>> {
        let folder = folder_key(folder);
        let key = folder.to_string_lossy();
        self.settings().project_of_folder_key(self.database(), &key)
    }

    pub fn switch_project(&self, target_project_id: &str) -> AppResult<BootstrapSnapshot> {
        if self.guest.is_some() {
            self.database().project_summary(target_project_id)?;
            self.remember_guest_project(target_project_id);
            return self.bootstrap();
        }
        self.change_projects(|database| {
            database.switch_project(&ProjectSwitchRequest {
                target_project_id: target_project_id.to_owned(),
                current_layout: None,
            })
        })?;
        self.bootstrap()
    }

    pub fn create_chat(&self, project_id: &str) -> AppResult<String> {
        let _saving = self.lock_layout();
        let layout = self.database().project_layout(project_id)?;
        self.database()
            .create_chat_with_parent(project_id, &layout, None)
    }

    pub fn create_side_thread(&self, project_id: &str, main_chat_id: &str) -> AppResult<String> {
        let _saving = self.lock_layout();
        let layout = self.database().project_layout(project_id)?;
        self.database()
            .create_side_thread(project_id, &layout, main_chat_id)
    }

    pub fn create_private_chat_in_background(&self) -> AppResult<String> {
        let _saving = self.lock_layout();
        let chat_id = uuid::Uuid::new_v4().to_string();
        sage_workbench_store::create_background_private_chat(self.database(), &chat_id)?;
        Ok(chat_id)
    }

    pub fn create_private_chat(&self) -> AppResult<String> {
        let chat_id = uuid::Uuid::new_v4().to_string();
        self.change_projects(|database| {
            sage_workbench_store::create_private_chat(database, &chat_id)
        })?;
        Ok(chat_id)
    }

    pub fn set_private_chat_project(
        &self,
        chat_id: &str,
        target_project_id: Option<&str>,
    ) -> AppResult<()> {
        let active_pid = self.database().active_project_id()?.unwrap_or_default();
        let _held = self.end_agents_before_move(&active_pid, chat_id)?;
        let saving = self.lock_layout();
        let current = self.database().project_layout(&active_pid)?;
        sage_workbench_store::set_private_chat_project(
            self.database(),
            &current,
            chat_id,
            target_project_id,
        )?;
        drop(saving);
        self.sync_active_project_to_acp();
        Ok(())
    }

    pub fn rename_chat(&self, project_id: &str, chat_id: &str, title: &str) -> AppResult<()> {
        let _saving = self.lock_layout();
        let layout = self.database().project_layout(project_id)?;
        sage_workbench_store::rename_chat(
            self.database(),
            &RenameChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
                title: title.to_owned(),
                current_layout: layout,
            },
        )
    }

    pub fn toggle_pin_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let _saving = self.lock_layout();
        sage_workbench_store::toggle_chat_pin(
            self.database(),
            &PinChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            },
        )
    }

    pub fn ensure_chat_pinned(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        let _saving = self.lock_layout();
        sage_workbench_store::set_chat_pinned(
            self.database(),
            &PinChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            },
            true,
        )
    }

    pub fn archive_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        let _saving = self.lock_layout();
        let thread = self.database().open_thread(project_id, chat_id)?;
        if thread
            .iter()
            .any(|chat| self.is_send_in_flight(&chat.chat_id))
        {
            return Err(AppError::InvalidRequest(
                "Wait until the message in this thread is sent before archiving it".into(),
            ));
        }
        let layout = self.database().project_layout(project_id)?;
        let chats = self.database().archive_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        if let Err(error) = self.settings().remember_archived_thread(chat_id, &chats) {
            tracing::warn!(%error, "the chats of an archived thread are listed one by one");
        }
        let chats: Vec<_> = chats.into_iter().map(|chat| chat.chat_id).collect();
        let held: Vec<_> = chats.iter().map(|chat| self.hold_sends(chat)).collect();
        let engine = self.clone();
        self.inner.tokio.spawn_blocking(move || {
            engine
                .acp()
                .release_idle_runtimes(std::time::Instant::now());
            drop(held);
        });
        Ok(chats)
    }

    pub fn restore_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let _saving = self.lock_layout();
        let layout = self.database().project_layout(project_id)?;
        let request = ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        };
        let chats = self.archived_thread(project_id, chat_id)?;
        self.database().restore_thread(&request, &chats)?;
        self.settings().forget_archived_thread(chat_id)
    }

    fn archived_thread(
        &self,
        project_id: &str,
        thread_id: &str,
    ) -> AppResult<Vec<ArchivedThreadChat>> {
        let mut chats = Vec::new();
        let mut thread = ArchivedThreadChat {
            chat_id: thread_id.to_owned(),
            main_chat_id: None,
        };
        for chat in self.settings().archived_thread(thread_id)? {
            if chat.chat_id == thread_id {
                thread = chat;
            } else if is_archived_chat(self.database(), project_id, &chat.chat_id)? {
                chats.push(chat);
            }
        }
        chats.reverse();
        chats.push(thread);
        Ok(chats)
    }

    pub(crate) fn list_archived_threads(&self, snapshot: &mut BootstrapSnapshot) -> AppResult<()> {
        let threads = self.settings().threads_of_archived_chats()?;
        for project in snapshot
            .projects
            .iter_mut()
            .chain(&mut snapshot.unscoped_chats)
        {
            let archived = &mut project.rail_archived;
            let ids: HashSet<_> = archived.iter().map(|chat| chat.id.clone()).collect();
            let mut other_chats = HashMap::<_, usize>::new();
            archived.retain(|chat| {
                let thread = threads.get(&chat.id).filter(|id| ids.contains(*id));
                if let Some(thread) = thread {
                    *other_chats.entry(thread).or_default() += 1;
                }
                thread.is_none()
            });
            for chat in archived {
                chat.other_chats = other_chats.get(&chat.id).copied().unwrap_or_default();
            }
        }
        Ok(())
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        let _held = self.end_agents_before_move(source_project_id, chat_id)?;
        let follows_chat = self.guest_project().as_deref() == Some(source_project_id);
        self.change_projects(|database| {
            let layout = database.project_layout(source_project_id)?;
            sage_workbench_store::move_chat(
                database,
                &MoveChatRequest {
                    project_id: source_project_id.to_owned(),
                    target_project_id: target_project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    current_layout: layout,
                },
            )?;
            sage_workbench_store::cleanup_empty_private_chats(database);
            Ok(())
        })?;
        if follows_chat {
            self.remember_guest_project(target_project_id);
        }
        Ok(())
    }

    fn end_agents_before_move(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<HeldSends>> {
        let thread = self.database().open_thread(project_id, chat_id)?;
        if thread
            .iter()
            .any(|chat| self.is_send_in_flight(&chat.chat_id))
        {
            return refuse("Wait until the message in this thread is sent before moving it");
        }
        let held = thread
            .iter()
            .map(|chat| self.hold_sends(&chat.chat_id))
            .collect();
        let moves = |owner: &RuntimeOwner| {
            owner.project_id.as_str() == project_id
                && thread
                    .iter()
                    .any(|chat| chat.chat_id == owner.chat_id.as_str())
        };
        self.block_on_tokio(self.inner.acp.release_unless_working(moves))
            .or_else(|release| refuse(release.message("moving")))?;
        Ok(held)
    }

    pub fn delete_archived_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        self.block_on_tokio(self.delete_archived_chat_async(project_id, chat_id))
    }

    pub async fn delete_archived_chat_async(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<String>> {
        let thread = self.archived_thread(project_id, chat_id)?;
        let chats: Vec<_> = thread.iter().map(|chat| chat.chat_id.as_str()).collect();
        self.database().admit_archived_delete(project_id, &chats)?;
        let delegation = self.inner.acp.delegation();
        for chat in &chats {
            let _ = delegation
                .prepare_parent_chat_purge(project_id.into(), (*chat).into())
                .await;
        }
        self.database().delete_archived_chats(project_id, &chats)?;
        let _ = self.settings().forget_archived_thread(chat_id);
        Ok(thread.into_iter().map(|chat| chat.chat_id).collect())
    }

    pub fn lock_layout(&self) -> MutexGuard<'_, ()> {
        self.inner
            .layout_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn persist_active_chat_id(&self, project_id: &str, chat_id: &str) {
        *self
            .inner
            .pending_active_chat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((project_id.to_owned(), chat_id.to_owned()));
        if self
            .inner
            .active_chat_writer_busy
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let engine = self.clone();
        let slot = std::sync::Arc::clone(&self.inner.pending_active_chat);
        let busy = std::sync::Arc::clone(&self.inner.active_chat_writer_busy);
        self.inner.tokio.spawn_blocking(move || {
            loop {
                let next = slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                let Some((pid, cid)) = next else {
                    busy.store(false, std::sync::atomic::Ordering::Release);
                    let recheck = slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .is_some();
                    if recheck && !busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        continue;
                    }
                    break;
                };
                let _saving = engine.lock_layout();
                let _ = engine.database().set_active_tab_id(&pid, &cid);
            }
        });
    }
}
