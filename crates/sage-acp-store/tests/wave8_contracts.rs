//! Black-box contract tests for Wave 8 & Wave 9 store fixes:
//! 1. S-18: `apply_harness_title_in` sets a title once from `default`/`prompt` and never
//!    overwrites an already-generated `harness` title or `user`-renamed title on Turn 2+.
//! 2. S-02 residual: `persist_turn_status_in` and `persist_live_item_in` admit any valid
//!    non-empty child-thread owner source (harness-neutral, not Codex-only) without `Conflict`.

use std::path::Path;

use sage_acp_core::ChatTitleSource;
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_acp_store::{
    AdapterStoreOwner, ChildLiveItemCommand, apply_harness_title_in, child_thread_parent_id,
    insert_chat_records, insert_project_row, open_migrated_database, persist_live_item_in,
    persist_turn_status_in, seed_empty_project,
};

#[test]
fn harness_title_is_written_once_and_never_overwritten_on_later_turns() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");
    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    insert_project_row(&tx, "p1", "Sage", 1).unwrap();
    seed_empty_project(&tx, "p1", None, 1).unwrap();
    insert_chat_records(&tx, "p1", "c1", "Chat: New chat", "{}", 1).unwrap();
    insert_chat_records(&tx, "p1", "c2", "Chat: User Renamed", "{}", 1).unwrap();
    tx.execute(
        "UPDATE chats SET title_source = 'user' WHERE project_id = 'p1' AND id = 'c2'",
        [],
    )
    .unwrap();
    apply_harness_title_in(
        &tx,
        "p1",
        "c1",
        "Sage App Codebase Architecture Analysis",
        10,
    )
    .unwrap();
    apply_harness_title_in(
        &tx,
        "p1",
        "c1",
        "Layer-By-Layer Explanation With Mermaid",
        20,
    )
    .unwrap();
    apply_harness_title_in(&tx, "p1", "c2", "Should Never Overwrite User Title", 20).unwrap();
    tx.commit().unwrap();

    let (c1_title, c1_source): (String, String) = conn
        .query_row(
            "SELECT title, title_source FROM chats WHERE project_id='p1' AND id='c1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(c1_title, "Chat: Sage App Codebase Architecture Analysis");
    assert_eq!(c1_source, ChatTitleSource::Harness.as_str());

    let (c2_title, c2_source): (String, String) = conn
        .query_row(
            "SELECT title, title_source FROM chats WHERE project_id='p1' AND id='c2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(c2_title, "Chat: User Renamed");
    assert_eq!(c2_source, ChatTitleSource::User.as_str());
}

#[test]
fn non_codex_child_turn_status_and_live_item_commit_without_conflict() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");

    let proj = SageProjectId::new();
    let chat = SageChatId::new();
    let session = SageAgentSessionId::new();
    let turn = SageTurnId::new();
    let parent_ext = ExternalId::new("externalSessionId", "ag-parent-1").unwrap();
    let child_ext = ExternalId::new("childThreadId", "ag-subagent-1").unwrap();
    let child_turn = ExternalId::new("childTurnId", "ag-subagent-1:turn").unwrap();

    {
        let mut conn = db.write_connection().unwrap();
        // Rebuild `acp_child_thread_owners` without the legacy Codex-only CHECK to prove
        // store queries themselves are harness-neutral and admit non-Codex owner sources.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE acp_child_thread_owners;
             CREATE TABLE acp_child_thread_owners (
               native_child_thread_id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL,
               chat_id TEXT NOT NULL,
               session_id TEXT NOT NULL,
               runtime_epoch INTEGER NOT NULL CHECK (runtime_epoch > 0),
               parent_thread_id TEXT NOT NULL,
               source TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               UNIQUE (project_id, chat_id, session_id, runtime_epoch, native_child_thread_id)
             ) STRICT;
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, proj.as_str(), "Sage", 1).unwrap();
        seed_empty_project(&tx, proj.as_str(), None, 1).unwrap();
        insert_chat_records(&tx, proj.as_str(), chat.as_str(), "Chat: Subagent", "{}", 1).unwrap();
        let hex64 = "a".repeat(64);
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               harness_version,model_id,external_session_id,capabilities_json,state,residency,
               legacy,revision,projection_revision,created_at,updated_at,terminal_at,resumes_session_id)
             VALUES(?1,?2,?3,1,'antigravity-acp',?5,NULL,NULL,?4,'{}','active','hot',0,1,1,1,1,NULL,NULL)",
            rusqlite::params![
                session.as_str(),
                proj.as_str(),
                chat.as_str(),
                parent_ext.as_str(),
                hex64
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
             VALUES(?1,?2,?3,1,1)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at,terminal_at,exit_kind)
             VALUES(?1,?2,?3,1,'running',?4,1,NULL,NULL)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str(), hex64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,?4,1,1,'ci-1','running','correlated',1,1,1,NULL)",
            rusqlite::params![
                turn.as_str(),
                proj.as_str(),
                chat.as_str(),
                session.as_str()
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,
               payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
             VALUES('item-collab-1',?1,?2,?3,?4,1,1,'primary',NULL,'collaboration','streaming',
               NULL,'ag-subagent-1','{}',2,?5,1,1,1,NULL)",
            rusqlite::params![
                proj.as_str(),
                chat.as_str(),
                session.as_str(),
                turn.as_str(),
                hex64
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,
               session_id,runtime_epoch,parent_thread_id,source,created_at)
             VALUES(?1,?2,?3,?4,1,?5,'acpSubAgentActivity',1)",
            rusqlite::params![
                child_ext.as_str(),
                proj.as_str(),
                chat.as_str(),
                session.as_str(),
                parent_ext.as_str(),
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_child_thread_bindings(item_id,project_id,chat_id,session_id,turn_id,
               runtime_epoch,native_child_thread_id,created_at)
             VALUES('item-collab-1',?1,?2,?3,?4,1,?5,1)",
            rusqlite::params![
                proj.as_str(),
                chat.as_str(),
                session.as_str(),
                turn.as_str(),
                child_ext.as_str(),
            ],
        )
        .unwrap();

        let owner = AdapterStoreOwner {
            project_id: proj.clone(),
            chat_id: chat.clone(),
            session_id: session.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            turn_id: turn.clone(),
            binding_digest: String::new(),
            external_session_id: parent_ext.clone(),
        };

        assert!(
            persist_turn_status_in(&tx, &owner, &child_ext, &child_turn, TurnState::Running, 10)
                .expect("non-Codex Running status commits without Conflict")
        );
        assert!(
            persist_live_item_in(
                &tx,
                &owner,
                &ChildLiveItemCommand {
                    child_thread_id: child_ext.clone(),
                    child_turn_id: child_turn.clone(),
                    item_id: ExternalId::new("itemId", "ag-subagent-1:reply").unwrap(),
                    role: Some(ChildTextRole::Assistant),
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    payload: NormalizedPayload::Text {
                        text: SafeText::new("text", "Inspected crates cleanly.").unwrap(),
                        phase: None,
                    },
                    now_millis: 15,
                },
            )
            .expect("non-Codex live item commits without Conflict")
        );
        assert!(
            persist_turn_status_in(
                &tx,
                &owner,
                &child_ext,
                &child_turn,
                TurnState::Completed,
                20,
            )
            .expect("non-Codex Completed status commits without Conflict")
        );
        tx.commit().unwrap();
    }

    assert_eq!(
        child_thread_parent_id(
            &db,
            "item-collab-1",
            proj.as_str(),
            chat.as_str(),
            session.as_str(),
            1,
            child_ext.as_str(),
        )
        .unwrap()
        .as_deref(),
        Some(parent_ext.as_str())
    );
}

#[test]
fn w56_title_attempt_summarizes_only_first_user_message() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");
    let proj = SageProjectId::new();
    let chat = SageChatId::new();
    let session = SageAgentSessionId::new();
    let turn = SageTurnId::new();
    let hex64 = "b".repeat(64);
    {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, proj.as_str(), "Sage", 1).unwrap();
        seed_empty_project(&tx, proj.as_str(), None, 1).unwrap();
        insert_chat_records(&tx, proj.as_str(), chat.as_str(), "Chat: New chat", "{}", 1).unwrap();
        tx.execute(
            "UPDATE chats SET projection_revision = 1 WHERE project_id = ?1 AND id = ?2",
            rusqlite::params![proj.as_str(), chat.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               harness_version,model_id,external_session_id,capabilities_json,state,residency,
               legacy,revision,projection_revision,created_at,updated_at,terminal_at,resumes_session_id)
             VALUES(?1,?2,?3,1,'pi-rpc',?4,NULL,NULL,'ext-1','{}','active','hot',0,1,1,1,1,NULL,NULL)",
            rusqlite::params![session.as_str(), proj.as_str(), chat.as_str(), hex64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
             VALUES(?1,?2,?3,1,1)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
               item_bytes,fact_count,fact_bytes,payload_bytes,revision)
             VALUES(?1,?2,?3,1,2,128,0,0,128,1)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT OR IGNORE INTO acp_project_usage(project_id,chat_count,session_count,
               turn_count,item_count,fact_count,payload_bytes,revision)
             VALUES(?1,1,1,1,2,0,128,1)",
            rusqlite::params![proj.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at,terminal_at,exit_kind)
             VALUES(?1,?2,?3,1,'running',?4,1,NULL,NULL)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str(), hex64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,?4,1,1,'ci-1','completed','correlated',1,1,1,2)",
            rusqlite::params![
                turn.as_str(),
                proj.as_str(),
                chat.as_str(),
                session.as_str()
            ],
        )
        .unwrap();
        for (id, ord, text) in [
            (
                "item-u0",
                0i64,
                r#"{"kind":"text","payload":{"text":"Read-only, change nothing: reply with OK"}}"#,
            ),
            (
                "item-a1",
                1i64,
                r#"{"kind":"text","payload":{"text":"System Instruction Violation Override refusal"}}"#,
            ),
        ] {
            tx.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,
                   payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,?5,1,?6,'primary',NULL,'text','completed',NULL,NULL,?7,?8,?9,1,1,1,2)",
                rusqlite::params![id, proj.as_str(), chat.as_str(), session.as_str(), turn.as_str(), ord, text, text.len() as i64, hex64],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let owner = sage_acp_protocol::scheduler::RuntimeOwner {
        project_id: proj,
        chat_id: chat,
        session_id: session,
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let sage_acp_store::TitleClaim::Started(attempt) =
        sage_acp_store::claim_title_attempt(&db, owner, turn, true).expect("claim title")
    else {
        panic!("expected Started title attempt");
    };
    assert_eq!(
        attempt.input,
        "User:\nRead-only, change nothing: reply with OK"
    );
    assert!(
        !attempt.input.contains("Assistant:"),
        "W56: title input must summarize only the user's first message, never assistant refusals"
    );
}
