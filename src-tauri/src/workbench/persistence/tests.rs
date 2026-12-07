use std::{fs, path::Path};

use rusqlite::params;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_domain::chat::ProjectLayoutRequest;
use sage_workbench_store::project_registry::create::ProjectCreateStore;
use sage_workbench_store::session_events::SessionEventStore;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::harnesses::HarnessCatalog;
use crate::workbench::persistence::store::WorkbenchStore;

mod last_used;
mod unavailable_binding;

fn database_with_project() -> (Database, String, String) {
    let database = crate::database::open_database(Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!("sage-bootstrap-chat-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    fs::remove_dir_all(root).unwrap();
    let chat_id = database
        .bootstrap_snapshot()
        .unwrap()
        .active_tab_id
        .unwrap();
    (database, project.id, chat_id)
}

fn seed_closed_simulator_history(
    database: &Database,
    chat_id: &str,
    user: &str,
    assistant: &str,
) -> String {
    let history = database
        .append_simulator_turn(chat_id, user, assistant)
        .unwrap();
    let mut connection = database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    transaction
        .execute(
            "DELETE FROM chat_session_heads WHERE session_id=?1",
            [&history.session_id],
        )
        .unwrap();
    let now = now_millis();
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closing',revision=revision+1,updated_at=?2
             WHERE id=?1 AND state='ready'",
            params![history.session_id, now],
        )
        .unwrap();
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closed',revision=revision+1,updated_at=?2,terminal_at=?2
             WHERE id=?1 AND state='closing'",
            params![history.session_id, now],
        )
        .unwrap();
    transaction.commit().unwrap();
    history.session_id
}

#[test]
fn restored_binding_identity_maps_through_curated_harness_metadata() {
    let base = std::env::temp_dir().join(format!("sage-binding-restore-{}", Uuid::new_v4()));
    fs::create_dir_all(&base).unwrap();
    let path = base.join("sage.db");
    let root = base.join("root");
    fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(&path).unwrap();
    let project_id = database.create_project_with_chat(&root).unwrap().id;
    let chat_id = database
        .bootstrap_snapshot()
        .unwrap()
        .active_tab_id
        .unwrap();
    let history = seed_closed_simulator_history(
        &database,
        &chat_id,
        "simulator history beside Codex",
        "preserved simulator answer",
    );
    let connection = database.connection();
    let payload = r#"{"kind":"text","payload":{"text":"normalized ACP"}}"#;
    let payload_digest = format!("{:x}", Sha256::digest(payload.as_bytes()));
    let payload_bytes = payload.len() as i64;
    connection
        .execute(
            "INSERT INTO agent_sessions(
               id,project_id,chat_id,ordinal,binding_id,binding_digest,model_id,external_session_id,
               capabilities_json,state,residency,legacy,revision,projection_revision,
               created_at,updated_at,terminal_at
             ) VALUES ('codex-session',?1,?2,1,'codex-app-server',?3,'codex-model','external-codex',
                       ?4,'ready','cold',0,0,2,2,2,NULL)",
            params![
                project_id,
                chat_id,
                "a".repeat(64),
                r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#
            ],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO session_runtime_epochs(
               project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,
               started_at,terminal_at,exit_kind
             ) VALUES (?1,?2,'codex-session',1,'exited',NULL,2,2,'test')",
            params![project_id, chat_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO turns(
               id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
               state,delivery_state,revision,created_at,updated_at,terminal_at
             ) VALUES ('codex-turn',?1,?2,'codex-session',1,0,'codex-intent',
                       'completed','correlated',0,2,2,2)",
            params![project_id, chat_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO items(
               id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,
               lifecycle,payload_json,payload_bytes,payload_digest,revision,
               created_at,updated_at,terminal_at
             ) VALUES ('codex-item',?1,?2,'codex-session','codex-turn',1,0,'primary','text',
                       'completed',?3,?4,?5,0,2,2,2)",
            params![project_id, chat_id, payload, payload_bytes, payload_digest],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO acp_session_usage(
               project_id,chat_id,session_id,turn_count,item_count,item_bytes,
               fact_count,fact_bytes,payload_bytes,revision
             ) VALUES (?1,?2,'codex-session',1,1,?3,0,0,?3,0)",
            params![project_id, chat_id, payload_bytes],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO chat_session_heads(
               project_id,chat_id,session_id,installed_revision,installed_at
             ) VALUES (?1,?2,'codex-session',2,2)",
            params![project_id, chat_id],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE chats SET projection_revision=3 WHERE id=?1",
            [&chat_id],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE agent_sessions SET projection_revision=3 WHERE id='codex-session'",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE acp_project_usage SET session_count=session_count+1,
                    turn_count=turn_count+1,item_count=item_count+1,
                    payload_bytes=payload_bytes+?2 WHERE project_id=?1",
            params![project_id, payload_bytes],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE acp_store_usage SET session_count=session_count+1,
                    turn_count=turn_count+1,item_count=item_count+1,
                    item_bytes=item_bytes+?1,shared_payload_bytes=shared_payload_bytes+?1
             WHERE singleton=1",
            [payload_bytes],
        )
        .unwrap();
    drop(connection);
    drop(database);

    let reopened = crate::database::open_database(&path).unwrap();
    let snapshot = reopened.bootstrap_snapshot().unwrap();
    assert_eq!(snapshot.session_id.as_deref(), Some("codex-session"));
    assert_eq!(snapshot.selected_harness_id.as_deref(), Some("codex"));
    assert_eq!(snapshot.selected_model_id.as_deref(), Some("codex-model"));
    assert_eq!(snapshot.messages.len(), 2);
    assert_eq!(snapshot.messages[0].session_id, history);
    assert_eq!(snapshot.messages[0].text, "simulator history beside Codex");
    assert_eq!(snapshot.messages[1].text, "preserved simulator answer");
    drop(reopened);
    fs::remove_dir_all(base).unwrap();
}
