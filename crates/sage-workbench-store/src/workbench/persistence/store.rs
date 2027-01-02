use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult, refuse},
    time::now_millis,
};
use sage_db::database::Database;
use sage_db::query::Query;
use sage_domain::{
    chat::ProjectLayoutRequest,
    harness::HarnessDefinition,
    project::{BootstrapSnapshot, ProjectSwitchRequest},
};
use sage_project::{MAX_PROJECTS, RootRecord};

use super::bootstrap::{OpenSession, load_chat_id, load_session, restore_harnesses};
use super::harness_catalog::HarnessCatalogRestore;
use super::persist_layout_in;
use crate::chat_rows::archived_chats_page_in;
use crate::project_registry::{ProjectRegistryStore, is_active_project, project_exists};
use crate::workbench::restore::{RestoredLayout, restore_layout};

pub const MAX_BOOTSTRAP_ARCHIVED_CHATS: usize = sage_acp_store::DEFAULT_SUMMARY_PAGE_SIZE;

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
    ) -> AppResult<BootstrapSnapshot> {
        self.project_snapshot_with_catalog(None, harnesses)
    }

    /// Without a project, the snapshot is of the active one.
    fn project_snapshot_with_catalog<C: HarnessCatalogRestore>(
        &self,
        project_id: Option<String>,
        harnesses: &C,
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
        self.bootstrap_snapshot_with_catalog(&EmptyHarnessCatalog)
    }

    fn project_snapshot_with_catalog<C: HarnessCatalogRestore>(
        &self,
        project_id: Option<String>,
        harnesses: &C,
    ) -> AppResult<BootstrapSnapshot> {
        let project_id = match project_id {
            Some(project_id) => Some(project_id),
            None => self.repair_active_project()?,
        };
        let projects = self.project_list()?;
        let unscoped_chats = crate::private_chat::list(self)?;
        if projects.len() > MAX_PROJECTS as usize {
            return Err(AppError::ResourceLimit(format!(
                "project registry exceeds its {MAX_PROJECTS}-project limit"
            )));
        }
        let Some(project_id) = project_id else {
            return Ok(BootstrapSnapshot {
                projects,
                unscoped_chats,
                ..BootstrapSnapshot::default()
            });
        };
        let project = self.project_summary(&project_id)?;
        let roots = self.root_records(&project_id)?;
        let connection = self.read_connection();
        let (restored, session) = open_project_in(&connection, &project_id, &roots)?;
        let archived_chats =
            archived_chats_page_in(&connection, &project_id, MAX_BOOTSTRAP_ARCHIVED_CHATS)?;
        let mut definitions =
            restore_harnesses(&connection, &project_id, &restored.tabs, harnesses)?;
        let (selected_harness_id, selected_model_id) = match &session {
            Some((_, binding_id, model_id)) => (
                Some(harnesses.restore_binding(binding_id, &mut definitions)),
                model_id.clone(),
            ),
            None => match last_used_harness(&connection, harnesses, &definitions)? {
                Some((harness_id, model_id)) => (Some(harness_id), model_id),
                None => (harnesses.preferred_available_harness_id(&definitions), None),
            },
        };
        drop(connection);
        Ok(BootstrapSnapshot {
            projects,
            unscoped_chats,
            project: Some(project),
            tabs: restored.tabs,
            archived_chats,
            active_tab_id: restored.active_tab_id,
            selected_root_id: restored.selected_root_id,
            selected_resource: restored.selected_resource,
            session_id: session.map(|(id, ..)| id),
            selected_harness_id,
            selected_model_id,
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
        self.change(|transaction| {
            if !is_active_project(transaction, &request.project_id)? {
                return refuse("layout does not belong to the active project");
            }
            persist_layout_in(transaction, request)
        })
    }

    fn set_active_tab_id(&self, project_id: &str, tab_id: &str) -> AppResult<()> {
        self.change(|transaction| {
            let exists: bool = transaction.value(
                "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2)",
                params![project_id, tab_id],
            )?;
            if !exists {
                return Ok(());
            }
            let now = now_millis();
            transaction.run(
                "INSERT INTO project_layouts (project_id, active_tab_id, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id) DO UPDATE SET
                   active_tab_id = excluded.active_tab_id,
                   updated_at = excluded.updated_at",
                params![project_id, tab_id, now],
            )?;
            Ok(())
        })
    }

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()> {
        let roots = self.root_records(&request.target_project_id)?;
        open_project_in(&self.connection(), &request.target_project_id, &roots)?;
        self.change(|transaction| switch_project_in(transaction, request))
    }
}

fn open_project_in(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &[RootRecord],
) -> AppResult<(RestoredLayout, Option<OpenSession>)> {
    let layout = restore_layout(connection, project_id, roots)?;
    let chat_id = load_chat_id(connection, project_id, layout.active_tab_id.as_deref())?;
    let session = load_session(connection, project_id, chat_id.as_deref())?;
    Ok((layout, session))
}

pub(crate) fn switch_project_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &ProjectSwitchRequest,
) -> AppResult<()> {
    if let Some(layout) = &request.current_layout {
        if !is_active_project(transaction, &layout.project_id)? {
            return refuse("project changed before the requested transition");
        }
        persist_layout_in(transaction, layout)?;
    }
    if !project_exists(transaction, &request.target_project_id)? {
        return refuse("target project does not exist");
    }
    let now = now_millis();
    transaction.run(
        "UPDATE app_state
             SET active_project_id = ?1, updated_at = ?2
             WHERE singleton = 1",
        params![request.target_project_id, now],
    )?;
    transaction.run(
        "UPDATE projects
             SET last_opened_at = ?2, updated_at = ?2
             WHERE id = ?1",
        params![request.target_project_id, now],
    )?;
    Ok(())
}

fn last_used_harness<C: HarnessCatalogRestore>(
    connection: &rusqlite::Connection,
    harnesses: &C,
    definitions: &[HarnessDefinition],
) -> AppResult<Option<(String, Option<String>)>> {
    let latest = connection.maybe(
        "SELECT binding_id, model_id FROM agent_sessions ORDER BY rowid DESC LIMIT 1",
        [],
        |row| <(String, Option<String>)>::try_from(row),
    )?;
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
