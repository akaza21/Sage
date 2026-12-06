use std::path::Path;

use rusqlite::{OptionalExtension, Transaction, params};
use sage_acp_store::chat_title::{ChatTitleSource, SIDE_CHAT_ID_PREFIX, placeholder_chat_title};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::{
    chat::{ProjectLayoutRequest, WorkbenchTab},
    project::{ProjectRootSummary, ProjectSummary, ProjectSwitchRequest},
    resource::ResourceRef,
};
use sage_project::{conservative_overlap_key, persisted_path_text};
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
        transaction
            .execute(
                "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES (?1,?2,?3,?3,?3)",
                params![project_id, name, now],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal) VALUES (?1,?2,?3,?4,0)",
                params![
                    root_id,
                    project_id,
                    persisted_path_text(&root)?,
                    conservative_overlap_key(&root)
                ],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO acp_project_usage(project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision) VALUES (?1,0,0,0,0,0,0,0)",
                [&project_id],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO project_layouts(project_id,active_tab_id,selected_root_id,selected_relative_path,updated_at) VALUES (?1,NULL,?2,NULL,?3)",
                params![project_id, root_id, now],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO app_state(singleton,active_project_id,updated_at) VALUES (1,?1,?2) ON CONFLICT(singleton) DO UPDATE SET active_project_id=excluded.active_project_id,updated_at=excluded.updated_at",
                params![project_id, now],
            )
            .db()?;
        insert_chat(&transaction, &project_id, None)?;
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
        let chat_id = insert_chat(&transaction, project_id, parent)?;
        transaction.commit().db()?;
        Ok(chat_id)
    }
}

fn insert_chat(
    transaction: &Transaction<'_>,
    project_id: &str,
    parent: Option<&str>,
) -> AppResult<String> {
    let chat_id = match parent {
        Some(_) => format!("{SIDE_CHAT_ID_PREFIX}{}", Uuid::new_v4()),
        None => Uuid::new_v4().to_string(),
    };
    let title = placeholder_chat_title(&chat_id);
    let now = now_millis();
    let metadata = parent.map_or_else(
        || "{}".to_owned(),
        |parent| serde_json::json!({"ephemeral": true, "parentChatId": parent}).to_string(),
    );
    transaction
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at,title_source)
             VALUES (?1,?2,(SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?2),?3,0,?4,?4,?5)",
            params![chat_id, project_id, title, now, ChatTitleSource::Default.as_str()],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,pinned,dirty,status,metadata_json,created_at,updated_at)
             VALUES (?1,?2,'chat',?3,(SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?2),0,0,'idle',?4,?5,?5)",
            params![chat_id, project_id, title, metadata, now],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at) VALUES (?1,?2,?2,?3)",
            params![project_id, chat_id, now],
        )
        .db()?;
    for statement in [
        "UPDATE project_layouts SET active_tab_id=?2,updated_at=?3 WHERE project_id=?1",
        "UPDATE acp_project_usage SET chat_count=chat_count+1,revision=revision+1 WHERE project_id=?1 AND ?2 IS NOT NULL AND ?3 IS NOT NULL",
        "UPDATE acp_store_usage SET chat_count=chat_count+1,revision=revision+1 WHERE singleton=1 AND ?1 IS NOT NULL AND ?2 IS NOT NULL AND ?3 IS NOT NULL",
    ] {
        transaction
            .execute(statement, params![project_id, chat_id, now])
            .db()?;
    }
    Ok(chat_id)
}
