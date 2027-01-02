use std::path::{Path, PathBuf};

use rusqlite::params;
use sage_acp_core::{
    CHAT_TITLE_PREFIX, ChatTitleSource, MAX_CHAT_TITLE_BYTES, canonical_chat_title,
};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    intent::ExternalId,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    ExistingImportRecord, IMPORT_HEADROOM_PERCENT, ImportHeadroomState, MaterializeImportCommand,
    MaterializedImportOutcome, StoreError, import_headroom_check, insert_chat_records,
    insert_project_row, insert_root, install_import, is_session_already_held, lookup_import_source,
    materialize_imported_session_in, seed_empty_project,
};
use sage_core::{
    error::{AppError, AppResult, refuse},
    limits::LIMITS,
    time::now_millis,
};
use sage_db::{database::Database, query::Query};
use sage_domain::chat::ProjectLayoutRequest;
use sage_project::{MAX_PROJECTS, persisted_path_text};
use uuid::Uuid;

use crate::{
    chat::{fork::insert_layout_chat, lifecycle::create::count_new_chat},
    project_registry::{active_project_id, folder_name, project_exists},
};

pub(crate) const UNTITLED_IMPORT: &str = "Imported session";
const MAX_IMPORT_ROOT_SCAN: i64 = 512;

pub(crate) fn import_title(title: &str) -> String {
    let mut chat = String::new();
    for word in title
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
    {
        let separator = usize::from(!chat.is_empty());
        if chat.len() + separator + word.len() > MAX_CHAT_TITLE_BYTES {
            break;
        }
        if separator == 1 {
            chat.push(' ');
        }
        chat.push_str(word);
    }
    canonical_chat_title(&chat).unwrap_or_else(|_| format!("{CHAT_TITLE_PREFIX}{UNTITLED_IMPORT}"))
}

fn map_store_error(error: StoreError) -> AppError {
    match error {
        StoreError::Conflict("importedSession") => {
            AppError::InvalidRequest("This session is already open in a Sage chat".into())
        }
        StoreError::Capacity { .. } => AppError::ResourceLimit(error.to_string()),
        other => AppError::InvalidRequest(other.to_string()),
    }
}

pub trait ImportChatStore {
    fn create_import_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        lister: &RuntimeOwner,
        thread: &ExternalId,
        title: &str,
        history_json: &str,
    ) -> AppResult<String>;

    fn create_materialized_import_chat(
        &self,
        project_id: &str,
        title: &str,
        command: &MaterializeImportCommand,
    ) -> AppResult<(String, MaterializedImportOutcome)>;

    fn create_unscoped_import_chat(
        &self,
        title: &str,
        command: &MaterializeImportCommand,
    ) -> AppResult<(String, String, MaterializedImportOutcome)>;

    fn create_background_import_project(&self, root: &Path) -> AppResult<String>;

    fn import_project_roots(&self) -> AppResult<Vec<(String, PathBuf)>>;

    fn check_import_headroom(&self, project_id: Option<&str>) -> AppResult<ImportHeadroomState>;

    fn lookup_import_source(
        &self,
        binding_id: &str,
        external_session_id: &str,
    ) -> AppResult<Option<ExistingImportRecord>>;

    fn is_import_session_held(
        &self,
        binding_id: &str,
        external_session_id: &str,
        include_deleted: bool,
    ) -> AppResult<bool>;
}

impl ImportChatStore for Database {
    fn create_import_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        lister: &RuntimeOwner,
        thread: &ExternalId,
        title: &str,
        history_json: &str,
    ) -> AppResult<String> {
        if current_layout.project_id != lister.project_id.as_str() {
            return refuse("The session belongs to another Project");
        }
        self.change(|transaction| {
            let chat_id = insert_layout_chat(
                transaction,
                current_layout,
                "Open a session in its own active Project",
            )?;
            let title = import_title(title);
            transaction.run(
                "UPDATE chats SET title=?3,title_source=?4 WHERE project_id=?1 AND id=?2",
                params![
                    current_layout.project_id,
                    chat_id,
                    title,
                    ChatTitleSource::Harness.as_str()
                ],
            )?;
            transaction.run(
                "UPDATE workbench_tabs SET title=?3 WHERE project_id=?1 AND id=?2",
                params![current_layout.project_id, chat_id, title],
            )?;
            let chat = SageChatId::parse(chat_id.clone())
                .map_err(|_| AppError::InvalidRequest("imported Chat id is invalid".into()))?;
            install_import(
                transaction,
                lister,
                &chat,
                thread,
                history_json,
                now_millis(),
            )
            .map_err(map_store_error)?;
            Ok(chat_id)
        })
    }

    fn create_materialized_import_chat(
        &self,
        project_id: &str,
        title: &str,
        command: &MaterializeImportCommand,
    ) -> AppResult<(String, MaterializedImportOutcome)> {
        let now = now_millis();
        let created_at = if command.created_at_ms > 0 {
            command.created_at_ms
        } else {
            now
        };
        let updated_at = command.updated_at_ms.max(created_at);
        let formatted_title = import_title(title);
        let project = SageProjectId::parse(project_id)
            .map_err(|_| AppError::InvalidRequest("import Project id is invalid".into()))?;
        self.change(|transaction| {
            if !project_exists(transaction, project_id)? {
                return refuse("Import target Project no longer exists");
            }
            let chat_id = Uuid::new_v4().to_string();
            insert_chat_records(
                transaction,
                project_id,
                &chat_id,
                &formatted_title,
                "{}",
                created_at,
            )?;
            transaction.run(
                "UPDATE chats SET title=?3,title_source=?4,created_at=?5,updated_at=?6
                 WHERE project_id=?1 AND id=?2",
                params![
                    project_id,
                    chat_id,
                    formatted_title,
                    ChatTitleSource::Harness.as_str(),
                    created_at,
                    updated_at,
                ],
            )?;
            transaction.run(
                "UPDATE workbench_tabs SET title=?3,created_at=?4,updated_at=?5
                 WHERE project_id=?1 AND id=?2",
                params![project_id, chat_id, formatted_title, created_at, updated_at],
            )?;
            count_new_chat(transaction, project_id)?;
            transaction.run(
                "UPDATE project_layouts SET active_tab_id=?2,updated_at=?3
                 WHERE project_id=?1 AND active_tab_id IS NULL",
                params![project_id, chat_id, now],
            )?;
            let chat = SageChatId::parse(chat_id.clone())
                .map_err(|_| AppError::InvalidRequest("imported Chat id is invalid".into()))?;
            let outcome =
                materialize_imported_session_in(transaction, &project, &chat, command, now)
                    .map_err(map_store_error)?;
            Ok((chat_id, outcome))
        })
    }

    fn create_unscoped_import_chat(
        &self,
        title: &str,
        command: &MaterializeImportCommand,
    ) -> AppResult<(String, String, MaterializedImportOutcome)> {
        if self.is_import_session_held(
            &command.binding_id,
            &command.external_session_id,
            command.include_deleted,
        )? {
            return Err(AppError::InvalidRequest(
                "This session is already open in a Sage chat".into(),
            ));
        }
        if self.check_import_headroom(None)? != ImportHeadroomState::Available {
            return Err(AppError::ResourceLimit(
                "Sage reached its 80% durable import headroom cap".into(),
            ));
        }
        let chat_id = Uuid::new_v4().to_string();
        crate::private_chat::create_in_background(self, &chat_id)?;
        let now = now_millis();
        let created_at = if command.created_at_ms > 0 {
            command.created_at_ms
        } else {
            now
        };
        let updated_at = command.updated_at_ms.max(created_at);
        let formatted_title = import_title(title);
        self.change(|transaction| {
            let project_id: String =
                transaction.value("SELECT project_id FROM chats WHERE id=?1", [&chat_id])?;
            transaction.run(
                "UPDATE chats SET title=?3,title_source=?4,created_at=?5,updated_at=?6
                 WHERE project_id=?1 AND id=?2",
                params![
                    project_id,
                    chat_id,
                    formatted_title,
                    ChatTitleSource::Harness.as_str(),
                    created_at,
                    updated_at,
                ],
            )?;
            transaction.run(
                "UPDATE workbench_tabs SET title=?3,created_at=?4,updated_at=?5
                 WHERE project_id=?1 AND id=?2",
                params![project_id, chat_id, formatted_title, created_at, updated_at],
            )?;
            let project = SageProjectId::parse(project_id.clone())
                .map_err(|_| AppError::InvalidRequest("private Project id is invalid".into()))?;
            let chat = SageChatId::parse(chat_id.clone())
                .map_err(|_| AppError::InvalidRequest("imported Chat id is invalid".into()))?;
            let outcome =
                materialize_imported_session_in(transaction, &project, &chat, command, now)
                    .map_err(map_store_error)?;
            Ok((project_id, chat_id.clone(), outcome))
        })
    }

    fn create_background_import_project(&self, root: &Path) -> AppResult<String> {
        let canonical = sage_core::win32_path::simplified(&root.canonicalize()?);
        if !canonical.is_dir() {
            return refuse("selected project root is not a directory");
        }
        persisted_path_text(&canonical)?;
        let _private_storage = crate::private_chat::lock_storage();
        crate::private_chat::require_user_root(self, &canonical)?;
        let raw_name = folder_name(&canonical);
        let clean_name: String = raw_name
            .chars()
            .filter(|c| !c.is_control())
            .take(crate::project_registry::create::MAX_PROJECT_NAME_CHARS)
            .collect();
        let name = if clean_name.trim().is_empty() {
            "Project"
        } else {
            clean_name.trim()
        };
        let project_id = Uuid::new_v4().to_string();
        let root_id = Uuid::new_v4().to_string();
        let now = now_millis();
        self.change(|transaction| {
            let previous_active = active_project_id(transaction)?;
            let count: i64 =
                transaction.value("SELECT COUNT(*) FROM projects WHERE kind='user'", [])?;
            if count >= MAX_PROJECTS {
                return Err(AppError::ResourceLimit(format!(
                    "Sage can hold {MAX_PROJECTS} projects."
                )));
            }
            insert_project_row(transaction, &project_id, name, now)?;
            insert_root(transaction, &project_id, &root_id, &canonical, 0)?;
            seed_empty_project(transaction, &project_id, Some(&root_id), now)?;
            if let Some(previous) = previous_active {
                transaction.run(
                    "UPDATE app_state SET active_project_id=?1 WHERE singleton=1",
                    [previous],
                )?;
            }
            Ok(project_id.clone())
        })
    }

    fn import_project_roots(&self) -> AppResult<Vec<(String, PathBuf)>> {
        self.read_connection().rows(
            "SELECT r.project_id, r.absolute_path
             FROM project_roots r
             JOIN projects p ON p.id = r.project_id
             WHERE p.kind = 'user'
             ORDER BY p.last_opened_at DESC, r.ordinal ASC
             LIMIT ?1",
            [MAX_IMPORT_ROOT_SCAN],
            |row| {
                let project_id: String = row.get(0)?;
                let raw_path: String = row.get(1)?;
                Ok((
                    project_id,
                    sage_core::win32_path::simplified(Path::new(&raw_path)),
                ))
            },
        )
    }

    fn check_import_headroom(&self, project_id: Option<&str>) -> AppResult<ImportHeadroomState> {
        let logical =
            import_headroom_check(&self.read_connection(), project_id).map_err(map_store_error)?;
        if logical != ImportHeadroomState::Available {
            return Ok(logical);
        }
        let physical_cap = LIMITS
            .migration
            .live_sqlite_bytes
            .saturating_mul(IMPORT_HEADROOM_PERCENT)
            / 100;
        if let Ok(snap) = self.physical_snapshot()
            && snap.main_file_bytes >= physical_cap
        {
            return Ok(ImportHeadroomState::GlobalLimitReached);
        }
        Ok(ImportHeadroomState::Available)
    }

    fn lookup_import_source(
        &self,
        binding_id: &str,
        external_session_id: &str,
    ) -> AppResult<Option<ExistingImportRecord>> {
        lookup_import_source(&self.read_connection(), binding_id, external_session_id)
            .map_err(map_store_error)
    }

    fn is_import_session_held(
        &self,
        binding_id: &str,
        external_session_id: &str,
        include_deleted: bool,
    ) -> AppResult<bool> {
        is_session_already_held(
            &self.read_connection(),
            binding_id,
            external_session_id,
            include_deleted,
        )
        .map_err(map_store_error)
    }
}
