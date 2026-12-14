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
    use sage_acp_core::Prompt;
    use sage_acp_protocol::contract::{
        ClientIntentId, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId,
    };
    use sage_acp_protocol::intent::{BindingId, ExternalId};
    use sage_acp_store::{
        ActivateSessionCommand, CompleteActivationCommand, PrepareTurnCommand, PrepareTurnStore,
        StartSessionCommand, activate_session, complete_activation, load_chat_page, start_session,
    };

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
    // Seed an idle completed session with 3 turns, items, facts, and a file-change snapshot.
    let digest = "a".repeat(64);
    let ready_caps = serde_json::to_string(
        &serde_json::from_str::<sage_acp_protocol::intent::CapabilitySnapshotV1>(
            r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#,
        )
        .unwrap(),
    )
    .unwrap();
    {
        let conn = db.write_connection().unwrap();
        conn.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
             VALUES('s-priv',?1,?2,0,'codex-app-server',?3,'ext-1',?4,'ready','cold',0,1,1,10,10)",
            rusqlite::params![priv_pid, private_chat_id, digest, ready_caps],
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
        let text_payload = serde_json::to_string(&serde_json::json!({
            "kind": "text",
            "payload": Prompt::new("prompt", "hello").unwrap().user_payload()
        }))
        .unwrap();
        let text_digest = sage_acp_store::hex_digest(text_payload.as_bytes());
        let payload_len = text_payload.len() as i64;
        for idx in 0..3_i64 {
            let tid = format!("t-priv-{idx}");
            let iid = format!("i-priv-{idx}");
            let intent = format!("intent-{idx}");
            let ts = 20 + idx * 10;
            conn.execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,'s-priv',1,?4,?5,'completed','correlated',1,?6,?6,?6)",
                rusqlite::params![tid, priv_pid, private_chat_id, idx, intent, ts],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,'s-priv',?4,1,0,'primary','text','completed',?5,?6,?7,1,?8,?8,?8)",
                rusqlite::params![iid, priv_pid, private_chat_id, tid, text_payload, payload_len, text_digest, ts],
            )
            .unwrap();
            let fact_json = r#"{"kind":"note"}"#;
            let fact_digest = sage_acp_store::hex_digest(fact_json.as_bytes());
            conn.execute(
                "INSERT INTO session_facts(project_id,chat_id,session_id,sequence,turn_id,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
                 VALUES(?1,?2,'s-priv',?3,?4,'note',?5,?6,?7,1,?8)",
                rusqlite::params![priv_pid, private_chat_id, idx + 1, tid, fact_json, fact_json.len() as i64, fact_digest, ts],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO acp_file_change_snapshots(item_id,project_id,chat_id,session_id,turn_id,runtime_epoch,diff_ordinal,snapshot_revision,root_id,relative_path,old_blob,new_blob,old_bytes,new_bytes,content_digest,created_at)
             VALUES('i-priv-0',?1,?2,'s-priv','t-priv-0',1,0,1,'root-1','README.md',X'61',X'62',1,1,?3,25)",
            rusqlite::params![priv_pid, private_chat_id, digest],
        )
        .unwrap();
        let img_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO chat_image_artifacts(id,project_id,chat_id,queue_id,session_id,turn_id,lifecycle,mime_type,width,height,full_bytes,full_sha256,thumbnail_bytes,thumbnail_sha256,label,created_at,updated_at)
             VALUES(?1,?2,?3,NULL,'s-priv','t-priv-0','retired','image/png',16,16,32,?4,16,?4,'shot.png',25,25)",
            rusqlite::params![img_id, priv_pid, private_chat_id, digest],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_queued_prompts(project_id,chat_id,prompts_json,updated_at)
             VALUES(?1,?2,'[]',25)",
            rusqlite::params![priv_pid, private_chat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision)
             VALUES(?1,?2,'s-priv',3,3,?3,3,45,?4,1)",
            rusqlite::params![priv_pid, private_chat_id, payload_len * 3, payload_len * 3 + 45],
        )
        .unwrap();
        conn.execute(
            "UPDATE acp_project_usage SET session_count=session_count+1,turn_count=turn_count+3,item_count=item_count+3,fact_count=fact_count+3,payload_bytes=payload_bytes+?2 WHERE project_id=?1",
            rusqlite::params![priv_pid, payload_len * 3 + 45],
        )
        .unwrap();
    }

    let triggers_before: i64 = db
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    sage_workbench_store::set_private_chat_project(
        &db,
        &layout,
        &private_chat_id,
        Some(&target_project.id),
    )
    .expect("private chat with completed turns must attach to user project");

    {
        let conn = db.connection();
        let triggers_after: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            triggers_after, triggers_before,
            "triggers must remain intact"
        );
        let guard_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM acp_chat_project_moves", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(guard_rows, 0, "move guard table must be cleared");
        let direct_mutate = conn.execute(
            "UPDATE turns SET project_id=?1 WHERE id='t-priv-0'",
            [&priv_pid],
        );
        assert!(
            direct_mutate.is_err(),
            "immutability trigger must still reject direct project_id mutation"
        );
        let moved_facts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_facts WHERE project_id=?1 AND chat_id=?2",
                rusqlite::params![target_project.id, private_chat_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(moved_facts, 3);
        let moved_snaps: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM acp_file_change_snapshots WHERE project_id=?1 AND chat_id=?2",
                rusqlite::params![target_project.id, private_chat_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(moved_snaps, 1);
        let moved_images: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chat_image_artifacts WHERE project_id=?1 AND chat_id=?2 AND session_id='s-priv'",
                rusqlite::params![target_project.id, private_chat_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(moved_images, 1, "session-linked image attachment must move");
        let moved_queued: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2",
                rusqlite::params![target_project.id, private_chat_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(moved_queued, 1, "queued prompt row must move");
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

    // Start a fresh session and send a follow-up turn in the target project, then read it back.
    let target_pid = SageProjectId::parse(&target_project.id).unwrap();
    let chat_id = SageChatId::parse(&private_chat_id).unwrap();
    let initial_page =
        load_chat_page(&db.connection(), target_pid.clone(), chat_id.clone(), None).unwrap();
    assert_eq!(initial_page.turns.as_slice().len(), 3);

    let (new_session_id, proj_rev) = {
        let mut conn = db.write_connection().unwrap();
        let started = start_session(
            &mut conn,
            StartSessionCommand {
                project_id: target_pid.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision: initial_page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "codex-app-server").unwrap(),
                binding_digest: digest.clone(),
                harness_version: None,
                model_id: None,
                now_millis: 100,
            },
        )
        .expect("start fresh session in target project");
        let activated = activate_session(
            &mut conn,
            ActivateSessionCommand {
                project_id: target_pid.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: started.session_id.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                artifact_digest: digest.clone(),
                now_millis: 101,
            },
        )
        .expect("activate fresh session");
        let completed = complete_activation(
            &mut conn,
            CompleteActivationCommand {
                project_id: target_pid.clone(),
                chat_id: chat_id.clone(),
                session_id: started.session_id.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                binding_digest: digest.clone(),
                artifact_digest: digest.clone(),
                external_session_id: ExternalId::new("externalSessionId", "ext-2").unwrap(),
                capabilities_json: ready_caps.to_owned(),
                now_millis: 102,
            },
        )
        .expect("complete activation");
        let _ = activated;
        (started.session_id, completed.projection_revision)
    };

    let prepared = db
        .acp_prepare_turn(PrepareTurnCommand {
            project_id: target_pid.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: chat_id.clone(),
            session_id: new_session_id,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            expected_projection_revision: proj_rev,
            client_intent_id: ClientIntentId::new(),
            prompt: Prompt::new("prompt", "follow-up in target project").unwrap(),
            now_millis: 105,
        })
        .expect("prepare follow-up turn in target project");
    let page_after = load_chat_page(&db.connection(), target_pid, chat_id, None).unwrap();
    assert_eq!(
        page_after.turns.as_slice().len(),
        4,
        "target project page must read back all 3 moved turns plus the new follow-up turn"
    );
    assert!(
        page_after
            .turns
            .as_slice()
            .iter()
            .any(|t| t.id == prepared.turn_id),
        "follow-up turn must appear in reloaded page"
    );
}

#[test]
fn session_move_fails_closed_for_forked_delegated_and_unhandled_project_tables() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-s115-fail-closed");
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
    let parent_chat = uuid::Uuid::new_v4().to_string();
    sage_workbench_store::create_private_chat(&db, None, &parent_chat).unwrap();
    let priv_pid: String = db
        .connection()
        .query_row(
            "SELECT project_id FROM chats WHERE id=?1",
            [&parent_chat],
            |r| r.get(0),
        )
        .unwrap();
    let forked_chat = db
        .create_chat_with_parent(&priv_pid, &live_layout(&db, &priv_pid), None)
        .unwrap();
    let delegated_chat = db
        .create_chat_with_parent(&priv_pid, &live_layout(&db, &priv_pid), None)
        .unwrap();
    let layout = live_layout(&db, &priv_pid);
    let digest = "b".repeat(64);
    let ready_caps = r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

    {
        let conn = db.write_connection().unwrap();
        conn.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
             VALUES('s-parent',?1,?2,0,'codex-app-server',?3,'ext',?4,'ready','cold',0,1,1,10,10)",
            rusqlite::params![priv_pid, parent_chat, digest, ready_caps],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
             VALUES(?1,?2,'s-parent',1,'exited',?3,10,20)",
            rusqlite::params![priv_pid, parent_chat, digest],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('t-s-parent',?1,?2,'s-parent',1,0,'t-s-parent','completed','correlated',1,20,20,20)",
            rusqlite::params![priv_pid, parent_chat],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
             VALUES(?1,?2,?1,?3,'s-parent','t-s-parent','nativeFork',30)",
            rusqlite::params![priv_pid, forked_chat, parent_chat],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,depth,role,access_mode,workspace_mode,lifecycle,created_at,updated_at)
             VALUES(?1,?2,?3,?3,1,'worker','readOnly','readOnly','completed',30,30)",
            rusqlite::params![delegated_chat, priv_pid, parent_chat],
        )
        .unwrap();
    }

    // 1. Forked chat fails closed.
    let fork_err = sage_workbench_store::set_private_chat_project(
        &db,
        &layout,
        &forked_chat,
        Some(&target_project.id),
    )
    .expect_err("forked chat must fail closed");
    assert_eq!(
        fork_err.public_message(),
        "This chat was forked, so it can't be moved to another project yet."
    );

    // 2. Delegated subthread fails closed.
    let del_err = sage_workbench_store::set_private_chat_project(
        &db,
        &layout,
        &delegated_chat,
        Some(&target_project.id),
    )
    .expect_err("delegated subthread must fail closed");
    assert!(
        del_err.to_string().to_lowercase().contains("delegated"),
        "unexpected delegated error: {del_err}"
    );

    // 3. Unknown project-scoped table without chat/session/turn ownership fails closed.
    let plain_chat = uuid::Uuid::new_v4().to_string();
    sage_workbench_store::create_private_chat(&db, None, &plain_chat).unwrap();
    let plain_pid: String = db
        .connection()
        .query_row(
            "SELECT project_id FROM chats WHERE id=?1",
            [&plain_chat],
            |r| r.get(0),
        )
        .unwrap();
    let plain_layout = live_layout(&db, &plain_pid);
    {
        let conn = db.write_connection().unwrap();
        conn.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
             VALUES('s-plain',?1,?2,0,'codex-app-server',?3,'ext',?4,'ready','cold',0,1,1,10,10)",
            rusqlite::params![plain_pid, plain_chat, digest, ready_caps],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
             VALUES(?1,?2,'s-plain',1,'exited',?3,10,20)",
            rusqlite::params![plain_pid, plain_chat, digest],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('t-s-plain',?1,?2,'s-plain',1,0,'t-s-plain','completed','correlated',1,20,20,20)",
            rusqlite::params![plain_pid, plain_chat],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE future_project_table(id TEXT PRIMARY KEY, project_id TEXT NOT NULL) STRICT",
            [],
        )
        .unwrap();
    }
    let unknown_err = sage_workbench_store::set_private_chat_project(
        &db,
        &plain_layout,
        &plain_chat,
        Some(&target_project.id),
    )
    .expect_err("unknown project-scoped table must fail closed");
    assert!(
        unknown_err.to_string().contains("future_project_table"),
        "error must name unhandled table: {unknown_err}"
    );

    let conn = db.connection();
    let fk_errors: i64 = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(1i64))
        .unwrap()
        .count() as i64;
    assert_eq!(
        fk_errors, 0,
        "FK integrity must hold after fail-closed moves"
    );
}
