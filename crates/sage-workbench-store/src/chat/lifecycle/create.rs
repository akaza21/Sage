use rusqlite::{Connection, params};
use uuid::Uuid;

use super::{require_one, validate_chat_identifier};
use crate::{
    chat_rows::{require_stored_tab_room, require_tab_room, show_chat_tab},
    project_registry::{is_active_project, project_exists},
    side_chat_storage::link_side_thread_in,
    workbench::persistence::persist_layout_in,
};
use sage_acp_core::{SIDE_CHAT_ID_PREFIX, placeholder_chat_title};
use sage_core::{
    error::{AppError, AppResult},
    limits::LIMITS,
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt, query::Query};
use sage_domain::chat::ProjectLayoutRequest;

pub trait ChatCreateStore {
    #[cfg(any(test, feature = "test-support"))]
    fn create_chat(&self, current_layout: &ProjectLayoutRequest) -> AppResult<String>;

    #[cfg(any(test, feature = "test-support"))]
    fn create_chat_on(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
    ) -> AppResult<String>;

    fn create_chat_with_parent(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        parent: Option<&str>,
    ) -> AppResult<String>;

    fn create_chat_with_identity(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        parent: Option<&str>,
        chat_id: Option<&str>,
    ) -> AppResult<String>;

    fn create_side_thread(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        main_chat_id: &str,
    ) -> AppResult<String>;
}

impl ChatCreateStore for Database {
    #[cfg(any(test, feature = "test-support"))]
    fn create_chat(&self, current_layout: &ProjectLayoutRequest) -> AppResult<String> {
        self.create_chat_on(&current_layout.project_id, current_layout)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn create_chat_on(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
    ) -> AppResult<String> {
        self.create_chat_with_parent(project_id, current_layout, None)
    }

    fn create_chat_with_parent(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        parent: Option<&str>,
    ) -> AppResult<String> {
        self.create_chat_with_identity(project_id, current_layout, parent, None)
    }

    fn create_chat_with_identity(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        parent: Option<&str>,
        chat_id: Option<&str>,
    ) -> AppResult<String> {
        validate_chat_identifier("Project ID", project_id)?;
        if let Some(chat_id) = chat_id {
            Uuid::parse_str(chat_id)
                .map_err(|_| AppError::InvalidRequest("Chat creation ID must be a UUID".into()))?;
            if parent.is_some() {
                return Err(AppError::InvalidRequest(
                    "Side Chat identity is assigned natively".into(),
                ));
            }
        }
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let chat_id = create_chat_in(&transaction, project_id, current_layout, parent, chat_id)?;
        transaction.commit().db()?;
        Ok(chat_id)
    }

    fn create_side_thread(
        &self,
        project_id: &str,
        current_layout: &ProjectLayoutRequest,
        main_chat_id: &str,
    ) -> AppResult<String> {
        validate_chat_identifier("Project ID", project_id)?;
        validate_chat_identifier("Main chat ID", main_chat_id)?;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        crate::side_chat_storage::refuse_persistence(&transaction, main_chat_id)?;
        let chat_id = create_chat_in(&transaction, project_id, current_layout, None, None)?;
        require_one(
            link_side_thread_in(&transaction, project_id, &chat_id, main_chat_id)?,
            "The thread's main chat is no longer in this project",
        )?;
        transaction.commit().db()?;
        Ok(chat_id)
    }
}

fn create_chat_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    current_layout: &ProjectLayoutRequest,
    parent: Option<&str>,
    chat_id: Option<&str>,
) -> AppResult<String> {
    if let Some(parent) = parent {
        crate::side_chat_storage::validate_parent(transaction, project_id, parent)?;
    }
    let source_is_active = is_active_project(transaction, project_id)?;
    if source_is_active {
        require_tab_room(current_layout.tabs.len())?;
        if current_layout.project_id != project_id {
            return Err(AppError::InvalidRequest(
                "Chat layout does not belong to the requested Project".into(),
            ));
        }
        persist_layout_in(transaction, current_layout)?;
    } else {
        if !project_exists(transaction, project_id)? {
            return Err(AppError::InvalidRequest(
                "Chat does not belong to that Project".into(),
            ));
        }
        require_stored_tab_room(transaction, project_id)?;
    }
    let switch_to_created = chat_id.is_some() && !source_is_active;
    if switch_to_created {
        crate::workbench::persistence::store::switch_project_in(
            transaction,
            &sage_domain::project::ProjectSwitchRequest {
                target_project_id: project_id.into(),
                current_layout: Some(current_layout.clone()),
            },
        )?;
    }
    insert_chat_with_identity(
        transaction,
        project_id,
        source_is_active || switch_to_created,
        parent,
        chat_id,
    )
}

pub fn insert_new_chat(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    source_is_active: bool,
    parent: Option<&str>,
) -> AppResult<String> {
    insert_chat_with_identity(transaction, project_id, source_is_active, parent, None)
}

pub(crate) fn insert_chat_with_identity(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    source_is_active: bool,
    parent: Option<&str>,
    chat_id: Option<&str>,
) -> AppResult<String> {
    crate::private_chat::admit_chat(transaction, project_id, parent)?;
    let chat_id = if parent.is_some() {
        format!("{SIDE_CHAT_ID_PREFIX}{}", Uuid::new_v4())
    } else {
        chat_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string())
    };
    let title = placeholder_chat_title(&chat_id);
    let now = now_millis();
    let metadata = parent.map_or_else(
        || "{}".to_owned(),
        |parent| serde_json::json!({"ephemeral":true,"parentChatId":parent}).to_string(),
    );
    sage_acp_store::insert_chat_records(transaction, project_id, &chat_id, title, &metadata, now)?;
    require_one(
        show_chat_tab(transaction, project_id, &chat_id, now)?,
        if source_is_active {
            "active Project layout disappeared during Chat creation"
        } else {
            "Project layout disappeared during Chat creation"
        },
    )?;
    count_new_chat(transaction, project_id)?;
    Ok(chat_id)
}

pub(crate) fn count_new_chat(connection: &Connection, project_id: &str) -> AppResult<()> {
    let durable = &LIMITS.durable;
    let project = connection.run(
        "UPDATE acp_project_usage SET chat_count=chat_count+1,revision=revision+1
         WHERE project_id=?1 AND chat_count<?2",
        params![project_id, durable.chats_per_project as i64],
    )?;
    if project == 0 {
        return Err(AppError::ResourceLimit(format!(
            "Project has reached its {}-Chat limit",
            durable.chats_per_project
        )));
    }
    let store = connection.run(
        "UPDATE acp_store_usage SET chat_count=chat_count+1,revision=revision+1
         WHERE singleton=1 AND chat_count<?1",
        [durable.chats_global as i64],
    )?;
    if store == 0 {
        return Err(AppError::ResourceLimit(format!(
            "Sage has reached its {}-Chat limit",
            durable.chats_global
        )));
    }
    Ok(())
}
