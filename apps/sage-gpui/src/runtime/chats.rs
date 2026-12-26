//! Project and chat SQLite lifecycle operations (create, switch, pin, rename, archive, move).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::load_chat_statuses;
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_domain::chat::{ChatLifecycleRequest, MoveChatRequest, PinChatRequest, RenameChatRequest};
use sage_domain::project::{BootstrapSnapshot, ProjectSwitchRequest};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{ChatRailStatusViewModel, project_chat_status};
use sage_workbench_store::{
    ArchivedChatDeleteStore, ArchivedThreadChat, ChatArchiveStore, ChatCreateStore, ChatMoveStore,
    ChatPinStore, ChatRenameStore, EditorBufferStore, ProjectCreateStore, ProjectRegistryStore,
    SavedEditorTabs, WorkbenchStore, is_archived_chat,
};

use super::worktrees::folder_key;
use super::{BackendRuntime, RuntimeInner};

struct SwitchCoordinator {
    latest_gen: AtomicU64,
    in_flight: AtomicUsize,
    mutex: Mutex<()>,
}

pub(crate) struct ProjectSwitchTicket {
    coord: Arc<SwitchCoordinator>,
    generation: u64,
}

impl Drop for ProjectSwitchTicket {
    fn drop(&mut self) {
        self.coord.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

static SWITCH_COORDINATORS: Mutex<Vec<(Weak<RuntimeInner>, Arc<SwitchCoordinator>)>> =
    Mutex::new(Vec::new());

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
        while let Ok(Some(active)) = self.inner.database.active_project_id() {
            let mut guard = lock(&self.inner.last_acp_project_id);
            if guard.as_deref() == Some(active.as_str()) {
                return;
            }
            let Ok(pid) = sage_acp_protocol::contract::SageProjectId::parse(&active) else {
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
            .filter_map(|id| sage_acp_protocol::contract::SageChatId::parse(id).ok());
        self.inner.acp.set_shown_chats(parsed);
    }

    pub fn create_project(&self, folder: &Path) -> AppResult<BootstrapSnapshot> {
        if let Some(project_id) = self.project_of_folder(folder)? {
            return self.switch_project(&project_id);
        }
        let _summary = self.inner.database.create_project_from_root(folder)?;
        self.sync_active_project_to_acp();
        self.bootstrap()
    }

    fn project_of_folder(&self, folder: &Path) -> AppResult<Option<String>> {
        let folder = folder_key(folder);
        let key = folder.to_string_lossy();
        self.inner
            .settings
            .project_of_folder_key(&self.inner.database, &key)
    }

    fn switch_coordinator(&self) -> Arc<SwitchCoordinator> {
        let ptr = Arc::as_ptr(&self.inner);
        let mut list = lock(&SWITCH_COORDINATORS);
        list.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, existing)) = list.iter().find(|(weak, _)| Weak::as_ptr(weak) == ptr) {
            return Arc::clone(existing);
        }
        let coord = Arc::new(SwitchCoordinator {
            latest_gen: AtomicU64::new(0),
            in_flight: AtomicUsize::new(0),
            mutex: Mutex::new(()),
        });
        list.push((Arc::downgrade(&self.inner), Arc::clone(&coord)));
        coord
    }

    pub(crate) fn begin_project_switch(&self) -> ProjectSwitchTicket {
        let coord = self.switch_coordinator();
        coord.in_flight.fetch_add(1, Ordering::AcqRel);
        let generation = coord.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
        ProjectSwitchTicket { coord, generation }
    }

    pub(crate) fn has_project_switch_in_flight(&self) -> bool {
        self.switch_coordinator().in_flight.load(Ordering::Acquire) > 0
    }

    pub(crate) fn switch_project_if_current(
        &self,
        target_project_id: &str,
        ticket: &ProjectSwitchTicket,
    ) -> AppResult<Option<BootstrapSnapshot>> {
        let _switch = lock(&ticket.coord.mutex);
        if ticket.coord.latest_gen.load(Ordering::Acquire) != ticket.generation {
            return Ok(None);
        }
        let saving = self.lock_layout();
        self.inner.database.switch_project(&ProjectSwitchRequest {
            target_project_id: target_project_id.to_owned(),
            current_layout: None,
        })?;
        self.sync_active_project_to_acp();
        drop(saving);
        if ticket.coord.latest_gen.load(Ordering::Acquire) != ticket.generation {
            return Ok(None);
        }
        self.bootstrap().map(Some)
    }

    pub fn switch_project(&self, target_project_id: &str) -> AppResult<BootstrapSnapshot> {
        let ticket = self.begin_project_switch();
        Ok(self
            .switch_project_if_current(target_project_id, &ticket)?
            .expect("fresh switch ticket cannot be superseded under switch lock"))
    }

    pub fn create_chat(&self, project_id: &str) -> AppResult<String> {
        let _saving = self.lock_layout();
        let layout = self.inner.database.project_layout(project_id)?;
        self.inner
            .database
            .create_chat_with_parent(project_id, &layout, None)
    }

    pub fn create_side_thread(&self, project_id: &str, main_chat_id: &str) -> AppResult<String> {
        let _saving = self.lock_layout();
        let layout = self.inner.database.project_layout(project_id)?;
        self.inner
            .database
            .create_side_thread(project_id, &layout, main_chat_id)
    }

    pub fn create_private_chat_in_background(&self) -> AppResult<String> {
        let _saving = self.lock_layout();
        let chat_id = uuid::Uuid::new_v4().to_string();
        sage_workbench_store::create_background_private_chat(&self.inner.database, &chat_id)?;
        Ok(chat_id)
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&self) -> AppResult<String> {
        let saving = self.lock_layout();
        let chat_id = uuid::Uuid::new_v4().to_string();
        sage_workbench_store::create_private_chat(&self.inner.database, &chat_id)?;
        drop(saving);
        self.sync_active_project_to_acp();
        Ok(chat_id)
    }

    /// Attaches an existing projectless (private) chat to a chosen user project (or detaches if `None`).
    pub fn set_private_chat_project(
        &self,
        chat_id: &str,
        target_project_id: Option<&str>,
    ) -> AppResult<()> {
        let saving = self.lock_layout();
        let active_pid = self.inner.database.active_project_id()?.unwrap_or_default();
        let current = self.inner.database.project_layout(&active_pid)?;
        sage_workbench_store::set_private_chat_project(
            &self.inner.database,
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
        let layout = self.inner.database.project_layout(project_id)?;
        self.inner.database.rename_chat(&RenameChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            title: title.to_owned(),
            current_layout: layout,
        })
    }

    pub fn toggle_pin_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let _saving = self.lock_layout();
        self.inner.database.pin_chat(&PinChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        })
    }

    /// Idempotently pins `chat_id` in `project_id`; returns `Ok(true)` if the row changed.
    pub fn ensure_chat_pinned(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        let _saving = self.lock_layout();
        self.inner.database.set_chat_pinned(
            &PinChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            },
            true,
        )
    }

    pub fn archive_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        let _saving = self.lock_layout();
        let thread = self.inner.database.open_thread(project_id, chat_id)?;
        if thread
            .iter()
            .any(|chat| self.is_send_in_flight(&chat.chat_id))
        {
            return Err(AppError::InvalidRequest(
                "Wait until the message in this thread is sent before archiving it".into(),
            ));
        }
        let layout = self.inner.database.project_layout(project_id)?;
        let chats = self.inner.database.archive_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        let settings = &self.inner.settings;
        if let Err(error) = settings.remember_archived_thread(chat_id, &chats) {
            tracing::warn!(%error, "the chats of an archived thread are listed one by one");
        }
        Ok(chats.into_iter().map(|chat| chat.chat_id).collect())
    }

    pub fn restore_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let _saving = self.lock_layout();
        let layout = self.inner.database.project_layout(project_id)?;
        let request = ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        };
        let chats = self.archived_thread(project_id, chat_id)?;
        self.inner.database.restore_thread(&request, &chats)?;
        self.inner.settings.forget_archived_thread(chat_id)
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
        for chat in self.inner.settings.archived_thread(thread_id)? {
            if chat.chat_id == thread_id {
                thread = chat;
            } else if is_archived_chat(&self.inner.database, project_id, &chat.chat_id)? {
                chats.push(chat);
            }
        }
        chats.reverse();
        chats.push(thread);
        Ok(chats)
    }

    pub(super) fn list_archived_threads(&self, snapshot: &mut BootstrapSnapshot) -> AppResult<()> {
        let threads = self.inner.settings.threads_of_archived_chats()?;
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
        let saving = self.lock_layout();
        let layout = self.inner.database.project_layout(source_project_id)?;
        self.inner.database.move_chat(&MoveChatRequest {
            project_id: source_project_id.to_owned(),
            target_project_id: target_project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })?;
        sage_workbench_store::cleanup_empty_private_chats(&self.inner.database);
        drop(saving);
        self.sync_active_project_to_acp();
        Ok(())
    }

    pub fn delete_archived_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        let thread = self.archived_thread(project_id, chat_id)?;
        let chats: Vec<_> = thread.iter().map(|chat| chat.chat_id.as_str()).collect();
        let database = &self.inner.database;
        database.admit_archived_delete(project_id, &chats)?;
        let delegation = self.inner.acp.delegation();
        for chat in &chats {
            let ready = delegation.prepare_parent_chat_purge(project_id.into(), (*chat).into());
            let _ = self.inner.tokio.block_on(ready);
        }
        database.delete_archived_chats(project_id, &chats)?;
        let _ = self.inner.settings.forget_archived_thread(chat_id);
        Ok(thread.into_iter().map(|chat| chat.chat_id).collect())
    }

    pub(super) fn lock_layout(&self) -> MutexGuard<'_, ()> {
        lock(&self.inner.layout_lock)
    }

    pub fn persist_active_chat_id(&self, project_id: &str, chat_id: &str) {
        *lock(&self.inner.pending_active_chat) = Some((project_id.to_owned(), chat_id.to_owned()));
        if self
            .inner
            .active_chat_writer_busy
            .swap(true, Ordering::AcqRel)
        {
            return;
        }
        let rt = self.clone();
        let slot = Arc::clone(&self.inner.pending_active_chat);
        let busy = Arc::clone(&self.inner.active_chat_writer_busy);
        self.inner.tokio.spawn_blocking(move || {
            loop {
                let Some((pid, cid)) = lock(&slot).take() else {
                    busy.store(false, Ordering::Release);
                    if lock(&slot).is_some() && !busy.swap(true, Ordering::AcqRel) {
                        continue;
                    }
                    break;
                };
                let _saving = rt.lock_layout();
                let _ = rt.inner.database.set_active_tab_id(&pid, &cid);
            }
        });
    }

    pub(crate) fn load_folder_tabs_data(
        &self,
        project_id: &str,
    ) -> (SavedEditorTabs, Vec<ResourceRef>, HashSet<String>) {
        let saved = self
            .settings()
            .editor_open_tabs(project_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        let unsaved = self
            .database()
            .unsaved_editor_files(project_id)
            .unwrap_or_default();
        let root_ids = self
            .database()
            .root_records(project_id)
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.id)
            .collect();
        (saved, unsaved, root_ids)
    }

    pub(crate) fn load_unsaved_park_folders(
        &self,
        candidates: &[String],
    ) -> Vec<(String, SavedEditorTabs, Vec<ResourceRef>, HashSet<String>)> {
        let Ok(dirty) = self
            .settings()
            .projects_with_unsaved_editor_buffers(self.database())
        else {
            return Vec::new();
        };
        let dirty: HashSet<String> = dirty.into_iter().collect();
        candidates
            .iter()
            .filter(|id| dirty.contains(*id))
            .filter_map(|id| {
                let (saved, unsaved, root_ids) = self.load_folder_tabs_data(id);
                (!unsaved.is_empty()).then(|| (id.clone(), saved, unsaved, root_ids))
            })
            .collect()
    }
}
