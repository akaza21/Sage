//! Black-box contract tests for Data cleanup purging `chat-search.db` alongside `sage.db`.
//!
//! Contracts locked in:
//! 1. `DataCleanupStore::clean_up(project, CleanupScope::Archived)` deletes archived chats from
//!    `sage.db` AND removes their indexed transcript entries from `chat-search.db` so deleted
//!    text is no longer searchable on disk, while keeping active chats searchable.

use std::time::Duration;

use sage_acp_store::open_migrated_database;
use sage_db::chat_search_index::IndexedChatItem;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ChatLifecycleRequest, ProjectLayoutRequest};
use sage_domain::harness::HarnessDefinition;
use sage_workbench_store::{
    ChatArchiveStore, ChatCreateStore, CleanupScope, DataCleanupStore, HarnessCatalogRestore,
    ProjectCreateStore, WorkbenchStore,
};

struct NoCatalog;

impl HarnessCatalogRestore for NoCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        Vec::new()
    }
    fn restore_binding(&self, binding_id: &str, _: &mut Vec<HarnessDefinition>) -> String {
        binding_id.to_owned()
    }
    fn harness_serving_binding(&self, _: &str) -> Option<String> {
        None
    }
    fn preferred_available_harness_id(&self, _: &[HarnessDefinition]) -> Option<String> {
        None
    }
}

fn live_layout(db: &sage_db::database::Database, project_id: &str) -> ProjectLayoutRequest {
    let snap = db.bootstrap_snapshot_with_catalog(&NoCatalog).unwrap();
    ProjectLayoutRequest {
        project_id: project_id.to_owned(),
        tabs: snap.tabs,
        active_tab_id: snap.active_tab_id,
        selected_root_id: snap.selected_root_id,
        selected_resource: snap.selected_resource,
    }
}

#[test]
fn data_cleanup_purges_deleted_chats_from_chat_search_index() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-cleanup-search-purge");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .expect("open migrated db");

    let project = db.create_project_from_root(&repo).unwrap();
    let archived_chat = db
        .create_chat_with_parent(&project.id, &live_layout(&db, &project.id), None)
        .unwrap();
    let live_chat = db
        .create_chat_with_parent(&project.id, &live_layout(&db, &project.id), None)
        .unwrap();
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.id.clone(),
        chat_id: archived_chat.clone(),
        current_layout: live_layout(&db, &project.id),
    })
    .unwrap();

    db.chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "i-1".into(),
            project_id: project.id.clone(),
            chat_id: archived_chat,
            session_id: "s-1".into(),
            turn_id: "t-1".into(),
            created_at: 10,
            ordinal: 1,
            content: "secret archived nebula tokenphrase".into(),
        })
        .unwrap();
    db.chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "i-2".into(),
            project_id: project.id.clone(),
            chat_id: live_chat.clone(),
            session_id: "s-2".into(),
            turn_id: "t-2".into(),
            created_at: 20,
            ordinal: 1,
            content: "active live nebula tokenphrase".into(),
        })
        .unwrap();

    assert_eq!(
        db.chat_search_index()
            .query(&project.id, "nebula tokenphrase", 10)
            .unwrap()
            .len(),
        2
    );

    let outcome = db.clean_up(&project.id, CleanupScope::Archived).unwrap();
    assert_eq!(outcome.deleted, 1);
    assert!(outcome.refusal.is_none());

    let remaining = db
        .chat_search_index()
        .query(&project.id, "nebula tokenphrase", 10)
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].chat_id, live_chat);
}

#[test]
fn s115_attaching_private_chat_with_reply_moves_sessions_and_preserves_fk_integrity() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-s115-private-move");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .expect("open migrated db");

    let target_project = db.create_project_from_root(&repo).unwrap();
    let private_chat_id = uuid::Uuid::new_v4().to_string();
    sage_workbench_store::create_private_chat(&db, None, &private_chat_id).unwrap();

    let priv_pid: String = db
        .connection()
        .query_row(
            "SELECT project_id FROM chats WHERE id=?1",
            [&private_chat_id],
            |r| r.get(0),
        )
        .unwrap();

    let layout = live_layout(&db, &priv_pid);
    // Seed an idle completed session + turn + session_usage + chat_session_heads on the private chat.
    {
        let conn = db.write_connection().unwrap();
        let digest = "a".repeat(64);
        let caps = r#"{"supportsSessionResume":false,"supportsCancellation":true,"supportsPermissions":false,"supportsLiveConfig":false,"supportsMcpStatus":false}"#;
        conn.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
             VALUES('s-priv',?1,?2,0,'codex-app-server',?3,'ext-1',?4,'ready','cold',0,1,1,10,10)",
            rusqlite::params![priv_pid, private_chat_id, digest, caps],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES(?1,?2,'s-priv',1,10)",
            rusqlite::params![priv_pid, private_chat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
             VALUES(?1,?2,'s-priv',1,'exited',?3,10,20)",
            rusqlite::params![priv_pid, private_chat_id, digest],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('t-priv',?1,?2,'s-priv',1,0,'intent-1','completed','correlated',1,10,20,20)",
            rusqlite::params![priv_pid, private_chat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision)
             VALUES(?1,?2,'s-priv',1,0,0,0,0,64,1)",
            rusqlite::params![priv_pid, private_chat_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE acp_project_usage SET session_count=session_count+1,turn_count=turn_count+1,payload_bytes=payload_bytes+64 WHERE project_id=?1",
            [&priv_pid],
        )
        .unwrap();
    }

    sage_workbench_store::set_private_chat_project(
        &db,
        &layout,
        &private_chat_id,
        Some(&target_project.id),
    )
    .expect("private chat with completed reply must attach to user project");

    let conn = db.connection();
    let moved_pid: String = conn
        .query_row(
            "SELECT project_id FROM chats WHERE id=?1",
            [&private_chat_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(moved_pid, target_project.id);
    let moved_session_pid: String = conn
        .query_row(
            "SELECT project_id FROM agent_sessions WHERE id='s-priv'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(moved_session_pid, target_project.id);
    let session_state: String = conn
        .query_row(
            "SELECT state FROM agent_sessions WHERE id='s-priv'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(session_state, "closed");
    let heads_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chat_session_heads WHERE chat_id=?1",
            [&private_chat_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(heads_left, 0);
    let fk_errors: i64 = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(1i64))
        .unwrap()
        .count() as i64;
    assert_eq!(fk_errors, 0, "foreign_key_check must pass after move");
}
