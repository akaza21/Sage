//! Chat-title contracts:
//! 1. W57-P1-1: Antigravity never starts an out-of-band `agy -p` title; it stays
//!    on Sage's heuristic prompt title (no process, no argv prompt).
//! 2. W57-P2-3: a completed chat whose title is deferred behind another chat's
//!    active turn opens no SQLite claim transaction until admission frees, backs
//!    its poll cadence off, and then generates its title exactly once.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use sage_acp_core::{
    ActiveTurnIntent, AdapterRuntimeError, HarnessAdapter, McpAdmission, ProjectionChangedV1,
    PumpIntent, TitleAdmission, TitleCapability, TitleLane, test_support::ScriptedAdapter,
};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::ExternalId,
};
use sage_acp_runtime::{
    ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, TurnNotice,
    chat_title::{DEFERRED_TITLE_POLL_CAP, TitleScheduler},
};
use sage_acp_store::{insert_chat_records, insert_project_row, open_migrated_database};
use sage_db::database::Database;

struct NoopPublisher;
impl ProjectionPublisher for NoopPublisher {
    fn publish_committed(
        &self,
        _event: ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        Ok(ProjectionPublishStatus::Published)
    }
    fn publish_committed_with(
        &self,
        _event: ProjectionChangedV1,
        _notice: TurnNotice,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        Ok(ProjectionPublishStatus::Published)
    }
}

#[test]
fn antigravity_title_stays_heuristic_and_never_spawns_agy_print() {
    let base = sage_test_support::temp_dir::TestTempDir::new("sage-agy-title");
    let mut fix = sage_binding_acp::test_support::make_agy_fixture_in(
        "title",
        base.path(),
        0,
        McpAdmission::default(),
    );
    sage_binding_acp::test_support::init_and_open(&mut fix, false);
    let runtime = &mut fix.runtime;
    assert_eq!(
        runtime.start_title("User:\nsecret first message"),
        Err(AdapterRuntimeError::UnsupportedCommand),
        "Antigravity must refuse generated titles before any process spawn"
    );
    assert!(!runtime.title_pending() && runtime.title_poll_after().is_none());
    assert!(runtime.poll_title().is_none() && runtime.take_title_result().is_none());
}

fn seed_completed_chat(db: &Database) -> (PumpIntent, SageChatId) {
    let (proj, chat) = (SageProjectId::new(), SageChatId::new());
    let (session, turn) = (SageAgentSessionId::new(), SageTurnId::new());
    let hex = "b".repeat(64);
    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    insert_project_row(&tx, proj.as_str(), "Sage", 1).unwrap();
    sage_acp_store::seed_empty_project(&tx, proj.as_str(), None, 1).unwrap();
    insert_chat_records(&tx, proj.as_str(), chat.as_str(), "Chat: New chat", "{}", 1).unwrap();
    let (p, c, s, t) = (
        proj.as_str(),
        chat.as_str(),
        session.as_str(),
        turn.as_str(),
    );
    let text = r#"{"kind":"text","payload":{"text":"Refactor the billing module"}}"#;
    tx.execute_batch(&format!(
        "UPDATE chats SET projection_revision=1 WHERE id='{c}';
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           harness_version,model_id,external_session_id,capabilities_json,state,residency,legacy,
           revision,projection_revision,created_at,updated_at,terminal_at,resumes_session_id)
           VALUES('{s}','{p}','{c}',1,'pi-rpc','{hex}',NULL,NULL,'ext-1','{{}}','active','hot',0,1,1,1,1,NULL,NULL);
         INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
           VALUES('{p}','{c}','{s}',1,1);
         INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,
           fact_count,fact_bytes,payload_bytes,revision) VALUES('{p}','{c}','{s}',1,1,64,0,0,64,1);
         INSERT OR IGNORE INTO acp_project_usage(project_id,chat_count,session_count,turn_count,
           item_count,fact_count,payload_bytes,revision) VALUES('{p}',1,1,1,1,0,64,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
           artifact_digest,started_at,terminal_at,exit_kind) VALUES('{p}','{c}','{s}',1,'running','{hex}',1,NULL,NULL);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
           state,delivery_state,revision,created_at,updated_at,terminal_at)
           VALUES('{t}','{p}','{c}','{s}',1,1,'ci-1','completed','correlated',1,1,1,2);
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,
           activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
           payload_digest,revision,created_at,updated_at,terminal_at)
           VALUES('item-u0','{p}','{c}','{s}','{t}',1,0,'primary',NULL,'text','completed',NULL,NULL,
           '{text}',{},'{hex}',1,1,1,2);",
        text.len()
    ))
    .unwrap();
    tx.commit().unwrap();
    let intent = PumpIntent {
        binding_digest: [0; 32],
        project_id: proj,
        chat_id: chat.clone(),
        session_id: session,
        external_session_id: ExternalId::new("externalSessionId", "ext-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        active_turn: ActiveTurnIntent::store_minted(turn).unwrap(),
    };
    (intent, chat)
}

#[test]
fn deferred_title_waits_for_admission_release_without_sqlite_polling() {
    let options = sage_db::database::DatabaseOptions {
        reader_busy_timeout: std::time::Duration::from_millis(500),
        storage_limits: sage_db::physical_storage::StorageLimits::production(),
    };
    let db = open_migrated_database(Path::new(":memory:"), options).unwrap();
    let (intent, chat) = seed_completed_chat(&db);
    let admission = Arc::new(TitleAdmission::default());
    let mut chat_a = TitleScheduler::new(
        db.clone(),
        Arc::new(NoopPublisher),
        TitleCapability::GenerateIsolated,
        Arc::clone(&admission),
    );
    let mut adapter = ScriptedAdapter::new().with_title("Billing Module Refactor");
    let chat_b_turn = admission.turn();
    chat_a.completed(&intent, &mut adapter);

    let transactions = Arc::new(AtomicUsize::new(0));
    {
        let mut conn = db.write_connection().unwrap();
        let (commits, rollbacks) = (Arc::clone(&transactions), Arc::clone(&transactions));
        conn.commit_hook(Some(move || {
            commits.fetch_add(1, Ordering::SeqCst);
            false
        }))
        .unwrap();
        conn.rollback_hook(Some(move || {
            rollbacks.fetch_add(1, Ordering::SeqCst);
        }))
        .unwrap();
    }
    for _ in 0..200 {
        assert!(chat_a.poll(&mut adapter).is_none());
    }
    assert_eq!(
        transactions.load(Ordering::SeqCst),
        0,
        "no claims while B runs"
    );
    assert_eq!(chat_a.poll_after(), Some(DEFERRED_TITLE_POLL_CAP));
    assert!(adapter.title_starts.lock().unwrap().is_empty());

    drop(chat_b_turn);
    for _ in 0..4 {
        chat_a.poll(&mut adapter);
    }
    assert!(
        chat_a.poll_after().is_none(),
        "title work settles once admitted"
    );
    assert_eq!(adapter.title_starts.lock().unwrap().len(), 1);
    let title: String = db
        .connection()
        .query_row(
            "SELECT title FROM chats WHERE id=?1",
            [chat.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title, "Chat: Billing Module Refactor");
}
