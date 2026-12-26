use std::path::Path;

use rusqlite::params;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_domain::{
    chat::{ProjectLayoutRequest, WorkbenchTab},
    project::{BootstrapSnapshot, ProjectListItem, ProjectSummary, ProjectSwitchRequest},
    resource::ResourceRef,
};
use sage_test_support::factories::TestFolders;
use serde_json::json;
use uuid::Uuid;

use crate::{
    chat::lifecycle::create::ChatCreateStore, project_registry::create::ProjectCreateStore,
    side_chat_storage::purge_side_chats, workbench::persistence::store::WorkbenchStore,
};

pub(crate) fn open_database(path: &Path) -> AppResult<Database> {
    let (connection, live_path_anchor) = sage_acp_store::open_or_migrate(path)?.into_parts();
    let database = Database::open(
        path,
        connection,
        live_path_anchor,
        DatabaseOptions {
            reader_busy_timeout: crate::chat::search::READER_BUSY_TIMEOUT,
            storage_limits: StorageLimits::production(),
        },
    )?;
    let _ = purge_side_chats(&database);
    crate::private_chat::cleanup_empty(&database);
    Ok(database)
}

pub(crate) fn empty_database() -> Database {
    open_database(Path::new(":memory:")).unwrap()
}

pub(crate) struct TestProject {
    pub(crate) database: Database,
    pub(crate) folders: TestFolders,
    pub(crate) id: String,
    pub(crate) root_id: String,
    pub(crate) chat_id: String,
}

impl TestProject {
    pub(crate) fn new() -> Self {
        let folders = TestFolders::new("sage-workbench-store");
        let database = open_database(&folders.path().join("sage.db")).unwrap();
        let project = database
            .create_project_with_chat(&folders.root("root"))
            .unwrap();
        Self {
            chat_id: database.bootstrap_snapshot().unwrap().tabs[0].id.clone(),
            root_id: project.roots[0].id.clone(),
            id: project.id,
            database,
            folders,
        }
    }

    pub(crate) fn reopen(self) -> Self {
        drop(self.database);
        Self {
            database: open_database(&self.folders.path().join("sage.db")).unwrap(),
            ..self
        }
    }

    pub(crate) fn snapshot(&self) -> BootstrapSnapshot {
        self.database.bootstrap_snapshot().unwrap()
    }

    pub(crate) fn snapshot_json(&self) -> serde_json::Value {
        serde_json::to_value(self.snapshot()).unwrap()
    }

    pub(crate) fn layout(&self) -> ProjectLayoutRequest {
        let snapshot = self.snapshot();
        ProjectLayoutRequest {
            project_id: snapshot.project.unwrap().id,
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_root_id: snapshot.selected_root_id,
            selected_resource: snapshot.selected_resource,
        }
    }

    pub(crate) fn persist_tabs(
        &self,
        tabs: Vec<WorkbenchTab>,
        active_tab_id: &str,
    ) -> AppResult<()> {
        self.database.persist_project_layout(&ProjectLayoutRequest {
            tabs,
            active_tab_id: Some(active_tab_id.into()),
            ..self.layout()
        })
    }

    pub(crate) fn show_tab(&self, id: &str) {
        self.persist_tabs(self.layout().tabs, id).unwrap();
    }

    pub(crate) fn add_chat(&self) -> String {
        self.database.create_chat(&self.layout()).unwrap()
    }

    pub(crate) fn add_project(&self, name: &str) -> ProjectSummary {
        self.database
            .create_project_with_chat(&self.folders.root(name))
            .unwrap()
    }

    pub(crate) fn switch_to(&self, project_id: &str) {
        self.database
            .switch_project(&ProjectSwitchRequest {
                target_project_id: project_id.into(),
                current_layout: Some(self.layout()),
            })
            .unwrap();
    }

    pub(crate) fn listed(&self, project_id: &str) -> ProjectListItem {
        let mut projects = self.snapshot().projects.into_iter();
        projects
            .find(|project| project.id == project_id)
            .expect("listed project")
    }

    pub(crate) fn resource(&self, path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: path.into(),
        }
    }

    pub(crate) fn execute(&self, sql: &str, params: impl rusqlite::Params) {
        self.database.connection().execute(sql, params).unwrap();
    }

    pub(crate) fn count(&self, sql: &str) -> i64 {
        self.database
            .connection()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    pub(crate) fn add_turn(&self, chat_id: &str, user: &str, assistant: &str) -> String {
        let session_id = Uuid::new_v4().to_string();
        let turn_id = Uuid::new_v4().to_string();
        let now = now_millis();
        let mut connection = self.database.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        let project_id: String = transaction
            .query_row(
                "SELECT project_id FROM chats WHERE id=?1",
                [chat_id],
                |row| row.get(0),
            )
            .unwrap();
        sage_acp_store::auto_title_first_prompt_in(&transaction, &project_id, chat_id, user, now)
            .unwrap();
        transaction
            .execute(
                "UPDATE chats SET projection_revision=1,updated_at=?2 WHERE id=?1",
                params![chat_id, now],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO agent_sessions(
                   id,project_id,chat_id,ordinal,binding_id,binding_digest,model_id,
                   external_session_id,capabilities_json,state,residency,legacy,revision,
                   projection_revision,created_at,updated_at
                 ) VALUES (?1,?2,?3,0,'sage-simulator',?4,'sim-fast',?1,?5,'ready','cold',0,0,1,?6,?6)",
                params![
                    session_id,
                    project_id,
                    chat_id,
                    "0".repeat(64),
                    CAPABILITIES,
                    now
                ],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO chat_session_heads(
                   project_id,chat_id,session_id,installed_revision,installed_at
                 ) VALUES (?1,?2,?3,1,?4)",
                params![project_id, chat_id, session_id, now],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO session_runtime_epochs(
                   project_id,chat_id,session_id,runtime_epoch,state,started_at,terminal_at,exit_kind
                 ) VALUES (?1,?2,?3,1,'exited',?4,?4,'simulatorSynchronous')",
                params![project_id, chat_id, session_id, now],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO turns(
                   id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
                   state,delivery_state,revision,created_at,updated_at,terminal_at
                 ) VALUES (?1,?2,?3,?4,1,0,?1,'completed','correlated',0,?5,?5,?5)",
                params![turn_id, project_id, chat_id, session_id, now],
            )
            .unwrap();
        for (ordinal, role, text) in [(0, "user", user), (1, "assistant", assistant)] {
            let payload = json!({ "role": role, "text": text }).to_string();
            transaction
                .execute(
                    "INSERT INTO items(
                       id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,
                       lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,
                       updated_at,terminal_at
                     ) VALUES (?1,?2,?3,?4,?5,1,?6,'primary','text','completed',?7,?8,?9,0,?10,?10,?10)",
                    params![
                        Uuid::new_v4().to_string(),
                        project_id,
                        chat_id,
                        session_id,
                        turn_id,
                        ordinal,
                        payload,
                        payload.len() as i64,
                        "0".repeat(64),
                        now
                    ],
                )
                .unwrap();
        }
        transaction.commit().unwrap();
        session_id
    }

    pub(crate) fn texts(&self, chat_id: &str) -> Vec<String> {
        self.database
            .connection()
            .prepare("SELECT payload_json->>'text' FROM items WHERE chat_id=?1 ORDER BY ordinal")
            .and_then(|mut found| found.query_map([chat_id], |row| row.get(0))?.collect())
            .unwrap()
    }
}

pub(crate) fn new_tab(id: &str, kind: &str, position: usize) -> WorkbenchTab {
    WorkbenchTab {
        id: id.into(),
        kind: kind.into(),
        title: id.into(),
        position: position as i64,
        pinned: false,
        dirty: false,
        status: None,
        updated_at: None,
        finished_at: None,
        resource: None,
        repository: None,
        diff_ref: None,
        browser_url: None,
        owner_chat_id: None,
    }
}

pub(crate) fn find_tab<'a>(tabs: &'a [WorkbenchTab], id: &str) -> &'a WorkbenchTab {
    tabs.iter().find(|tab| tab.id == id).expect("open tab")
}

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"sage-simulator-v1","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":true,"cancel":false,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":2,"configCount":0}"#;
