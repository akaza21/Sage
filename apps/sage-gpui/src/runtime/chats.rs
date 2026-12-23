//! Project and chat SQLite lifecycle operations (create, switch, pin, rename, archive, move).

use std::collections::HashMap;
use std::path::Path;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::load_chat_statuses;
use sage_core::error::AppResult;
use sage_domain::chat::{
    ChatDeleteRequest, ChatLifecycleRequest, MoveChatRequest, PinChatRequest, ProjectLayoutRequest,
    RenameChatRequest,
};
use sage_domain::project::{BootstrapSnapshot, ProjectSwitchRequest};
use sage_ui_model::{ChatRailStatusViewModel, project_chat_status};
use sage_workbench_store::{
    ArchivedChatDeleteStore, ChatArchiveStore, ChatCreateStore, ChatMoveStore, ChatPinStore,
    ChatRenameStore, ProjectCreateStore, ProjectRegistryStore, WorkbenchStore,
};

use super::BackendRuntime;

impl BackendRuntime {
    pub(crate) fn load_rail_statuses(
        &self,
        chats: impl IntoIterator<Item = (String, Vec<SageChatId>)>,
    ) -> HashMap<String, ChatRailStatusViewModel> {
        chats
            .into_iter()
            .filter_map(|(project, ids)| {
                let project = SageProjectId::parse(&project).ok()?;
                load_chat_statuses(self.database(), project, ids).ok()
            })
            .flatten()
            .map(|status| {
                let view = project_chat_status(status);
                (view.status.chat_id.as_str().to_owned(), view.rail)
            })
            .collect()
    }

    /// Synchronizes `AcpService` (including `ProjectionNotifier.active_project`) whenever the
    /// active project in SQLite changes, so live projection events are never suppressed or
    /// tripped into `TupleContention` across multi-project switches.
    pub fn sync_active_project_to_acp(&self) {
        let Some(active) = self.inner.database.active_project_id().ok().flatten() else {
            return;
        };
        let mut guard = self
            .inner
            .last_acp_project_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.as_deref() == Some(active.as_str()) {
            return;
        }
        if let Ok(pid) = sage_acp_protocol::contract::SageProjectId::parse(&active)
            && self.inner.acp.project_switched(&pid).is_ok()
        {
            self.inner.acp.acknowledge_projection_bootstrap();
            *guard = Some(active);
        }
    }

    pub fn set_shown_chats(&self, chat_ids: impl IntoIterator<Item = String>) {
        let parsed = chat_ids
            .into_iter()
            .filter_map(|id| sage_acp_protocol::contract::SageChatId::parse(id).ok());
        self.inner.acp.set_shown_chats(parsed);
    }

    pub(super) fn rail_limits(&self) -> sage_workbench_store::RailChatLimits {
        self.inner
            .rail_limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// "Show more": grows one project's rail window for every later `bootstrap`,
    /// which serves expanded rails through the store's single rail query path.
    pub fn expand_project_rail(&self, project_id: &str, limit: usize) {
        const MAX_EXPANDED_PROJECTS: usize = 256;
        let mut limits = self
            .inner
            .rail_limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if limits.len() < MAX_EXPANDED_PROJECTS || limits.contains_key(project_id) {
            limits.insert(project_id.to_owned(), limit);
        }
    }

    pub fn create_project(&self, folder: &Path) -> AppResult<BootstrapSnapshot> {
        let _summary = self.inner.database.create_project_from_root(folder)?;
        self.invalidate_layout_cache();
        self.sync_active_project_to_acp();
        self.bootstrap()
    }

    pub fn switch_project(&self, target_project_id: &str) -> AppResult<BootstrapSnapshot> {
        let active = self.inner.database.active_project_id()?.unwrap_or_default();
        let current_layout = self.current_layout_for(&active);
        self.inner.database.switch_project(&ProjectSwitchRequest {
            target_project_id: target_project_id.to_owned(),
            current_layout,
        })?;
        self.invalidate_layout_cache();
        self.sync_active_project_to_acp();
        self.bootstrap()
    }

    pub fn create_chat(&self, project_id: &str) -> AppResult<String> {
        let layout = self.current_layout_for(project_id);
        let id = self
            .inner
            .database
            .create_chat_with_parent(project_id, &layout, None)?;
        self.invalidate_layout_cache();
        Ok(id)
    }

    pub fn create_private_chat_in_background(&self) -> AppResult<String> {
        let chat_id = uuid::Uuid::new_v4().to_string();
        sage_workbench_store::create_background_private_chat(&self.inner.database, &chat_id)?;
        self.invalidate_layout_cache();
        Ok(chat_id)
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&self) -> AppResult<String> {
        let chat_id = uuid::Uuid::new_v4().to_string();
        let current = self
            .inner
            .database
            .active_project_id()?
            .map(|pid| self.current_layout_for(&pid));
        sage_workbench_store::create_private_chat(
            &self.inner.database,
            current.as_ref(),
            &chat_id,
        )?;
        self.invalidate_layout_cache();
        self.sync_active_project_to_acp();
        Ok(chat_id)
    }

    /// Attaches an existing projectless (private) chat to a chosen user project (or detaches if `None`).
    pub fn set_private_chat_project(
        &self,
        chat_id: &str,
        target_project_id: Option<&str>,
    ) -> AppResult<()> {
        let active_pid = self.inner.database.active_project_id()?.unwrap_or_default();
        let current = self.current_layout_for(&active_pid);
        sage_workbench_store::set_private_chat_project(
            &self.inner.database,
            &current,
            chat_id,
            target_project_id,
        )?;
        self.invalidate_layout_cache();
        self.sync_active_project_to_acp();
        Ok(())
    }

    pub fn rename_chat(&self, project_id: &str, chat_id: &str, title: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.rename_chat(&RenameChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            title: title.to_owned(),
            current_layout: layout,
        })?;
        self.invalidate_layout_cache();
        Ok(())
    }

    pub fn toggle_pin_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        self.inner.database.pin_chat(&PinChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        })
    }

    /// Idempotently pins `chat_id` in `project_id`; returns `Ok(true)` if the row changed.
    pub fn ensure_chat_pinned(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        self.inner.database.set_chat_pinned(
            &PinChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            },
            true,
        )
    }

    pub fn archive_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.archive_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        self.invalidate_layout_cache();
        Ok(())
    }

    pub fn restore_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.restore_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        self.invalidate_layout_cache();
        Ok(())
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        let layout = self.current_layout_for(source_project_id);
        self.inner.database.move_chat(&MoveChatRequest {
            project_id: source_project_id.to_owned(),
            target_project_id: target_project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        sage_workbench_store::cleanup_empty_private_chats(&self.inner.database);
        self.invalidate_layout_cache();
        self.sync_active_project_to_acp();
        Ok(())
    }

    pub fn delete_archived_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let _ = self.inner.tokio.block_on(
            self.inner
                .acp
                .delegation()
                .prepare_parent_chat_purge(project_id.to_owned(), chat_id.to_owned()),
        );
        self.inner
            .database
            .delete_archived_chat(&ChatDeleteRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            })?;
        let _ = self
            .inner
            .database
            .chat_search_index()
            .delete_chat(project_id, chat_id);
        Ok(())
    }

    pub(super) fn invalidate_layout_cache(&self) {
        *self
            .inner
            .last_layout
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Persists the user's last selected chat in `project_layouts.active_tab_id` off the UI
    /// thread via an ordered single-writer coalescing slot (`CC4`/`FF2`/`P3-11`) without
    /// rewriting `chat_tabs` or allowing rapid switches to overwrite a newer selection.
    pub(crate) fn turn_started_since(&self, chat_id: &str, since: i64) -> bool {
        sage_acp_store::turn_started_since(self.database(), chat_id, since).unwrap_or(true)
    }

    pub fn persist_active_chat_id(&self, project_id: &str, chat_id: &str) {
        if let Ok(mut guard) = self.inner.last_layout.lock()
            && let Some(cached) = guard.as_mut()
            && cached.project_id == project_id
        {
            if cached.active_tab_id.as_deref() == Some(chat_id) {
                return;
            }
            cached.active_tab_id = Some(chat_id.to_owned());
        }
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
        let db = self.inner.database.clone();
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
                let _ = db.set_active_tab_id(&pid, &cid);
            }
        });
    }

    pub(super) fn current_layout_for(&self, project_id: &str) -> ProjectLayoutRequest {
        if let Some(cached) = self
            .inner
            .last_layout
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|layout| layout.project_id == project_id)
            .cloned()
        {
            return cached;
        }
        let matched = self
            .bootstrap()
            .ok()
            .filter(|s| s.project.as_ref().is_some_and(|p| p.id == project_id));
        ProjectLayoutRequest {
            project_id: project_id.to_owned(),
            tabs: matched.as_ref().map(|s| s.tabs.clone()).unwrap_or_default(),
            active_tab_id: matched.as_ref().and_then(|s| s.active_tab_id.clone()),
            selected_root_id: matched.as_ref().and_then(|s| s.selected_root_id.clone()),
            selected_resource: matched.and_then(|s| s.selected_resource),
        }
    }
}
