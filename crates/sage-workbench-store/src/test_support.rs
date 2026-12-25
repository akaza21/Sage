use std::{fs, path::Path};

use rusqlite::params;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_domain::{
    chat::{ProjectLayoutRequest, WorkbenchTab},
    project::BootstrapSnapshot,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    project_registry::create::ProjectCreateStore, workbench::persistence::store::WorkbenchStore,
};

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"sage-simulator-v1","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":true,"cancel":false,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":2,"configCount":0}"#;

pub fn database_with_project_using<E: std::fmt::Debug>(
    open: impl FnOnce(&Path) -> Result<Database, E>,
) -> (Database, String, String) {
    let database = open(Path::new(":memory:")).expect("open in-memory database");
    let root = std::env::temp_dir().join(format!("sage-bootstrap-chat-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create temp project root");
    let project = database
        .create_project_with_chat(&root)
        .expect("create project with chat");
    fs::remove_dir_all(root).expect("cleanup temp project root");
    let chat_id = database
        .bootstrap_snapshot()
        .expect("bootstrap snapshot")
        .active_tab_id
        .expect("active tab id");
    (database, project.id, chat_id)
}

/// A ready session with one finished turn, as the chat's current session.
pub fn seed_turn(database: &Database, chat_id: &str, user: &str, assistant: &str) -> String {
    let session_id = Uuid::new_v4().to_string();
    let turn_id = Uuid::new_v4().to_string();
    let now = now_millis();
    let mut connection = database.write_connection().expect("write connection");
    let transaction = connection.transaction().expect("transaction");
    let project_id: String = transaction
        .query_row(
            "SELECT project_id FROM chats WHERE id=?1",
            [chat_id],
            |row| row.get(0),
        )
        .expect("chat's project");
    sage_acp_store::auto_title_first_prompt_in(&transaction, &project_id, chat_id, user, now)
        .expect("title the chat");
    transaction
        .execute(
            "UPDATE chats SET projection_revision=1,updated_at=?2 WHERE id=?1",
            params![chat_id, now],
        )
        .expect("advance the chat");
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
        .expect("insert session");
    transaction
        .execute(
            "INSERT INTO chat_session_heads(
               project_id,chat_id,session_id,installed_revision,installed_at
             ) VALUES (?1,?2,?3,1,?4)",
            params![project_id, chat_id, session_id, now],
        )
        .expect("install session");
    transaction
        .execute(
            "INSERT INTO session_runtime_epochs(
               project_id,chat_id,session_id,runtime_epoch,state,started_at,terminal_at,exit_kind
             ) VALUES (?1,?2,?3,1,'exited',?4,?4,'simulatorSynchronous')",
            params![project_id, chat_id, session_id, now],
        )
        .expect("insert runtime epoch");
    transaction
        .execute(
            "INSERT INTO turns(
               id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
               state,delivery_state,revision,created_at,updated_at,terminal_at
             ) VALUES (?1,?2,?3,?4,1,0,?1,'completed','correlated',0,?5,?5,?5)",
            params![turn_id, project_id, chat_id, session_id, now],
        )
        .expect("insert turn");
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
            .expect("insert item");
    }
    transaction.commit().expect("commit seeded turn");
    session_id
}

pub fn stored_texts(database: &Database, chat_id: &str) -> Vec<String> {
    database
        .connection()
        .prepare("SELECT payload_json->>'text' FROM items WHERE chat_id=?1 ORDER BY ordinal")
        .and_then(|mut statement| statement.query_map([chat_id], |row| row.get(0))?.collect())
        .expect("stored texts")
}

pub fn seed_closed_simulator_history(
    database: &Database,
    chat_id: &str,
    user: &str,
    assistant: &str,
) -> String {
    let session_id = seed_turn(database, chat_id, user, assistant);
    let mut connection = database.write_connection().expect("write connection");
    let transaction = connection.transaction().expect("transaction");
    transaction
        .execute(
            "DELETE FROM chat_session_heads WHERE session_id=?1",
            [&session_id],
        )
        .expect("delete chat session head");
    let now = now_millis();
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closing',revision=revision+1,updated_at=?2
             WHERE id=?1 AND state='ready'",
            params![session_id, now],
        )
        .expect("mark session closing");
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closed',revision=revision+1,updated_at=?2,terminal_at=?2
             WHERE id=?1 AND state='closing'",
            params![session_id, now],
        )
        .expect("mark session closed");
    transaction.commit().expect("commit closed history");
    session_id
}

pub fn layout_request_from_snapshot(snapshot: &BootstrapSnapshot) -> ProjectLayoutRequest {
    ProjectLayoutRequest {
        project_id: snapshot.project.as_ref().unwrap().id.clone(),
        tabs: snapshot.tabs.clone(),
        active_tab_id: snapshot.active_tab_id.clone(),
        selected_root_id: snapshot.selected_root_id.clone(),
        selected_resource: snapshot.selected_resource.clone(),
    }
}

pub fn browser_tab(
    id: &str,
    title: &str,
    position: i64,
    url: &str,
    owner_chat_id: Option<String>,
) -> WorkbenchTab {
    WorkbenchTab {
        id: id.into(),
        kind: "browser".into(),
        title: title.into(),
        position,
        pinned: false,
        dirty: false,
        status: None,
        updated_at: None,
        finished_at: None,
        resource: None,
        repository: None,
        diff_ref: None,
        browser_url: Some(url.into()),
        owner_chat_id,
    }
}
