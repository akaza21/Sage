use rusqlite::{OptionalExtension, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::database::Database;
use sage_db::error::SqliteResultExt;
use sage_domain::{
    chat::ProjectLayoutRequest,
    harness::HarnessDefinition,
    project::{BootstrapSnapshot, ProjectSwitchRequest},
};
use sage_project::MAX_PROJECTS;

use super::bootstrap::{
    active_project_in, empty_snapshot, load_chat_id, load_session, restore_harnesses,
};
use super::harness_catalog::HarnessCatalogRestore;
use super::persist_layout_in;
use crate::chat_rows::archived_chats_in;
use crate::project_registry::ProjectRegistryStore;
use crate::session_events::SessionEventStore;
use crate::workbench::restore::restore_layout;

#[cfg(any(test, feature = "test-support"))]
pub(crate) struct EmptyHarnessCatalog;

#[cfg(any(test, feature = "test-support"))]
impl HarnessCatalogRestore for EmptyHarnessCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        Vec::new()
    }

    fn restore_binding(
        &self,
        binding_id: &str,
        _definitions: &mut Vec<HarnessDefinition>,
    ) -> String {
        binding_id.to_owned()
    }

    fn harness_serving_binding(&self, _binding_id: &str) -> Option<String> {
        None
    }

    fn preferred_available_harness_id(&self, _definitions: &[HarnessDefinition]) -> Option<String> {
        None
    }
}

pub trait WorkbenchStore {
    #[cfg(any(test, feature = "test-support"))]
    fn bootstrap_snapshot(&self) -> AppResult<BootstrapSnapshot>;

    fn bootstrap_snapshot_with_catalog<C: HarnessCatalogRestore>(
        &self,
        harnesses: &C,
        rail_limits: &crate::RailChatLimits,
    ) -> AppResult<BootstrapSnapshot>;

    fn project_layout(&self, project_id: &str) -> AppResult<ProjectLayoutRequest>;

    fn persist_project_layout(&self, request: &ProjectLayoutRequest) -> AppResult<()>;

    /// Targeted single-row update of `project_layouts.active_tab_id` (`CC4`/`P2-2`/`FF2`)
    /// without rewriting `workbench_tabs` or `chat_tabs`.
    fn set_active_tab_id(&self, project_id: &str, tab_id: &str) -> AppResult<()>;

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()>;
}

impl WorkbenchStore for Database {
    #[cfg(any(test, feature = "test-support"))]
    fn bootstrap_snapshot(&self) -> AppResult<BootstrapSnapshot> {
        self.bootstrap_snapshot_with_catalog(&EmptyHarnessCatalog, &crate::RailChatLimits::new())
    }

    fn bootstrap_snapshot_with_catalog<C: HarnessCatalogRestore>(
        &self,
        harnesses: &C,
        rail_limits: &crate::RailChatLimits,
    ) -> AppResult<BootstrapSnapshot> {
        let active_project_id = self.repair_active_project()?;
        let projects = self.project_list(rail_limits)?;
        let unscoped_chats = crate::private_chat::list(self)?;
        if projects.len() > MAX_PROJECTS as usize {
            return Err(AppError::ResourceLimit(format!(
                "project registry exceeds its {MAX_PROJECTS}-project limit"
            )));
        }
        let Some(project_id) = active_project_id else {
            let mut snapshot = empty_snapshot(projects);
            snapshot.unscoped_chats = unscoped_chats;
            snapshot.harnesses = harnesses.definitions();
            return Ok(snapshot);
        };
        let project = self.project_summary(&project_id)?;
        let roots = self.root_records(&project_id)?;
        let (
            tabs,
            archived_chats,
            active_tab_id,
            selected_root_id,
            selected_resource,
            chat_id,
            session,
        ) = {
            let connection = self.connection();
            let restored = restore_layout(&connection, &project_id, &roots)?;
            let archived_chats = archived_chats_in(&connection, &project_id)?;
            let chat_id =
                load_chat_id(&connection, &project_id, restored.active_tab_id.as_deref())?;
            let session = load_session(&connection, &project_id, chat_id.as_deref())?;
            (
                restored.tabs,
                archived_chats,
                restored.active_tab_id,
                restored.selected_root_id,
                restored.selected_resource,
                chat_id,
                session,
            )
        };
        let messages = match &chat_id {
            Some(id) => self.messages_for_chat(id)?,
            None => Vec::new(),
        };
        let mut definitions = restore_harnesses(&self.connection(), &project_id, &tabs, harnesses)?;
        let (selected_harness_id, selected_model_id) = match &session {
            Some((_, binding_id, model_id)) => (
                Some(harnesses.restore_binding(binding_id, &mut definitions)),
                model_id.clone(),
            ),
            None => match last_used_harness(&self.connection(), harnesses, &definitions)? {
                Some((harness_id, model_id)) => (Some(harness_id), model_id),
                None => (harnesses.preferred_available_harness_id(&definitions), None),
            },
        };
        Ok(BootstrapSnapshot {
            transition_epoch: 0,
            projects,
            unscoped_chats,
            project: Some(project),
            tabs,
            archived_chats,
            active_tab_id,
            selected_root_id,
            selected_resource,
            harnesses: definitions,
            session_id: session.as_ref().map(|value| value.0.clone()),
            selected_harness_id,
            selected_model_id,
            messages,
            turn_changes: Vec::new(),
            recovered_buffers: Vec::new(),
            recovery_notice: None,
        })
    }

    fn project_layout(&self, project_id: &str) -> AppResult<ProjectLayoutRequest> {
        let roots = self.root_records(project_id)?;
        let restored = restore_layout(&self.connection(), project_id, &roots)?;
        Ok(ProjectLayoutRequest {
            project_id: project_id.to_owned(),
            tabs: restored.tabs,
            active_tab_id: restored.active_tab_id,
            selected_root_id: restored.selected_root_id,
            selected_resource: restored.selected_resource,
        })
    }

    fn persist_project_layout(&self, request: &ProjectLayoutRequest) -> AppResult<()> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let active = active_project_in(&transaction)?;
        if active.as_deref() != Some(request.project_id.as_str()) {
            return Err(AppError::InvalidRequest(
                "layout does not belong to the active project".into(),
            ));
        }
        persist_layout_in(&transaction, request)?;
        transaction.commit().db()?;
        Ok(())
    }

    fn set_active_tab_id(&self, project_id: &str, tab_id: &str) -> AppResult<()> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let exists: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2)",
                params![project_id, tab_id],
                |row| row.get(0),
            )
            .db()?;
        if !exists {
            return Ok(());
        }
        let now = now_millis();
        transaction
            .execute(
                "INSERT INTO project_layouts (project_id, active_tab_id, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id) DO UPDATE SET
                   active_tab_id = excluded.active_tab_id,
                   updated_at = excluded.updated_at",
                params![project_id, tab_id, now],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(())
    }

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        switch_project_in(&transaction, request)?;
        transaction.commit().db()?;
        Ok(())
    }
}

pub(crate) fn switch_project_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &ProjectSwitchRequest,
) -> AppResult<()> {
    if let Some(layout) = &request.current_layout {
        if active_project_in(transaction)?.as_deref() != Some(layout.project_id.as_str()) {
            return Err(AppError::InvalidRequest(
                "project changed before the requested transition".into(),
            ));
        }
        persist_layout_in(transaction, layout)?;
    }
    let target_exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .db()?;
    if !target_exists {
        return Err(AppError::InvalidRequest(
            "target project does not exist".into(),
        ));
    }
    let now = now_millis();
    transaction
        .execute(
            "UPDATE app_state
             SET active_project_id = ?1, updated_at = ?2
             WHERE singleton = 1",
            params![request.target_project_id, now],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE projects
             SET last_opened_at = ?2, updated_at = ?2
             WHERE id = ?1",
            params![request.target_project_id, now],
        )
        .db()?;
    Ok(())
}

fn last_used_harness<C: HarnessCatalogRestore>(
    connection: &rusqlite::Connection,
    harnesses: &C,
    definitions: &[HarnessDefinition],
) -> AppResult<Option<(String, Option<String>)>> {
    let latest = connection
        .query_row(
            "SELECT binding_id, model_id FROM agent_sessions ORDER BY rowid DESC LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .db()?;
    Ok(latest.and_then(|(binding_id, model_id)| {
        let harness_id = harnesses.harness_serving_binding(&binding_id)?;
        definitions
            .iter()
            .any(|definition| {
                definition.id == harness_id
                    && (definition.install_state == "available"
                        || definition.install_state == "detecting"
                        || definition.version_checking)
            })
            .then_some((harness_id, model_id))
    }))
}
