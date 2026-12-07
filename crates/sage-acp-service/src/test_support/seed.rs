use std::path::Path;

use sage_acp_store::project_seed;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::rusqlite::{OptionalExtension, params};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::{
    chat::{ProjectLayoutRequest, WorkbenchTab},
    project::{ProjectRootSummary, ProjectSummary, ProjectSwitchRequest},
    resource::ResourceRef,
};
use uuid::Uuid;

pub struct BootstrapProject {
    pub id: String,
}

pub struct Bootstrap {
    pub project: Option<BootstrapProject>,
    pub tabs: Vec<WorkbenchTab>,
    pub active_tab_id: Option<String>,
    pub selected_root_id: Option<String>,
    pub selected_resource: Option<ResourceRef>,
}

pub trait ProjectCreateStore {
    fn create_project_with_chat(&self, root: &Path) -> AppResult<ProjectSummary>;
}

pub trait WorkbenchStore {
    fn bootstrap_snapshot(&self) -> AppResult<Bootstrap>;
    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()>;
}

pub trait ChatCreateStore {
    fn create_chat(&self, layout: &ProjectLayoutRequest) -> AppResult<String>;
    fn create_chat_with_parent(
        &self,
        project_id: &str,
        layout: &ProjectLayoutRequest,
        parent: Option<&str>,
    ) -> AppResult<String>;
}

impl ProjectCreateStore for Database {
    fn create_project_with_chat(&self, root: &Path) -> AppResult<ProjectSummary> {
        let root = sage_core::win32_path::simplified(&root.canonicalize()?);
        let project_id = Uuid::new_v4().to_string();
        let root_id = Uuid::new_v4().to_string();
        let name = root.file_name().map_or_else(
            || "Project".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let now = now_millis();
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        project_seed::insert_project_row(&transaction, &project_id, &name, now)?;
        project_seed::insert_root(&transaction, &project_id, &root_id, &root, 0)?;
        project_seed::seed_empty_project(&transaction, &project_id, Some(&root_id), now)?;
        project_seed::seed_chat_in(&transaction, &project_id, None, now)?;
        transaction.commit().db()?;
        Ok(ProjectSummary {
            is_internal: false,
            id: project_id,
            name: name.clone(),
            roots: vec![ProjectRootSummary {
                id: root_id,
                name,
                ordinal: 0,
                availability: "available".into(),
                message: None,
            }],
        })
    }
}

impl WorkbenchStore for Database {
    fn bootstrap_snapshot(&self) -> AppResult<Bootstrap> {
        let (project, active_tab_id, selected_root_id) = self
            .connection()
            .query_row(
                "SELECT l.project_id,l.active_tab_id,l.selected_root_id FROM project_layouts l
                 JOIN app_state a ON a.singleton=1 AND a.active_project_id=l.project_id",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .db()?
            .map_or((None, None, None), |(id, tab, root)| (Some(id), tab, root));
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT id,kind,title,position,pinned,dirty,status FROM workbench_tabs
                 WHERE project_id=?1 ORDER BY position",
            )
            .db()?;
        let tabs = statement
            .query_map([project.as_deref().unwrap_or_default()], |row| {
                Ok(serde_json::json!({
                    "id": row.get::<_, String>(0)?,
                    "kind": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "position": row.get::<_, i64>(3)?,
                    "pinned": row.get::<_, bool>(4)?,
                    "dirty": row.get::<_, bool>(5)?,
                    "status": row.get::<_, Option<String>>(6)?,
                    "resource": null,
                }))
            })
            .db()?
            .filter_map(|tab| serde_json::from_value(tab.ok()?).ok())
            .collect();
        Ok(Bootstrap {
            project: project.map(|id| BootstrapProject { id }),
            tabs,
            active_tab_id,
            selected_root_id,
            selected_resource: None,
        })
    }

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()> {
        self.connection()
            .execute(
                "UPDATE app_state SET active_project_id=?1,updated_at=?2 WHERE singleton=1",
                params![request.target_project_id, now_millis()],
            )
            .db()?;
        Ok(())
    }
}

impl ChatCreateStore for Database {
    fn create_chat(&self, layout: &ProjectLayoutRequest) -> AppResult<String> {
        self.create_chat_with_parent(&layout.project_id, layout, None)
    }

    fn create_chat_with_parent(
        &self,
        project_id: &str,
        _layout: &ProjectLayoutRequest,
        parent: Option<&str>,
    ) -> AppResult<String> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let chat_id = project_seed::seed_chat_in(&transaction, project_id, parent, now_millis())?;
        transaction.commit().db()?;
        Ok(chat_id)
    }
}
