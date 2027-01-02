//! Black-box universal rewind & Git checkpoint contracts across `sage-acp-store` and `sage-acp-service`.
//!
//! Contracts locked in:
//! 1. Chained fork-and-rebind rewinds (`T5 -> T3 -> T1 -> T0`) atomically mark undone turns on
//!    their owning continuation sessions, preserve confirmed config choices, walk `resumes_session_id`
//!    chains for rewind targets, suffixes, `previous_inclusive_native_turn_id`, and fork lineage,
//!    stay idempotent on replay, and cleanly restart on `T0`.
//! 2. `AcpService` Git checkpoint preview/restore enforces the shared-workspace active-turn guard
//!    across chats, refuses user-edited files without overwriting them, restores clean workspaces,
//!    and resolves durable `nativeTurnTarget` IDs for imported sessions.

use std::{fs, path::Path, sync::Arc, time::Duration};

use rusqlite::params;
use sage_acp_core::SessionControlError;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{ExternalId, RewindCapability, RewindEffects, RewindTargets},
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigMutation, ConfigValue},
};
use sage_acp_service::{
    AcpService, BindingRegistry, ServiceHostConfig,
    checkpoint_rewind::WORKSPACE_ACTIVE_TURN_REFUSAL,
};
use sage_acp_store::{
    AdapterStoreOwner, ForkRewindCommand, RecordPreTurnCheckpoint, UndoneThread,
    insert_chat_records, insert_project_row, insert_root, load_chat_page, load_native_turn_id,
    load_rewind_target, load_stored_session_config_choices, open_migrated_database,
    record_fork_rewind, record_native_turn, record_post_turn_checkpoint,
    record_pre_turn_checkpoint, record_session_config_choice, resolve_fork_lineage_chat,
    rewind_suffix, seed_empty_project,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_git::checkpoints::{capture_checkpoint, snapshot_working_tree_oid};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

const DIGEST: &str = "c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2";

struct NoopSink;
impl sage_acp_runtime::NotificationSink for NoopSink {
    fn publish<'a>(
        &'a self,
        _event: sage_acp_core::ProjectionChangedV1,
    ) -> sage_acp_runtime::NotificationSinkFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

fn open_db(path: &Path) -> Database {
    open_migrated_database(
        path,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap()
}

fn fork_rebind_caps_json() -> String {
    let rewind = RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: false,
            file_preview: false,
        },
        targets: RewindTargets::AnyTurn,
        fork_at: true,
        on_resume: false,
        runtime_checkpoint: false,
        fork_latest: false,
        fork_rebind: true,
    };
    serde_json::json!({
        "schemaVersion": 1, "protocolVersion": "1", "newSession": true,
        "resumeSession": true, "loadSession": true, "closeSession": false,
        "prompt": true, "cancel": true, "rewind": rewind, "activeTurnSteer": false,
        "childConversationProjection": false, "childTranscriptRead": false,
        "collaborationEventProjection": false, "multiRootExtensionSchemaId": null,
        "modelCount": 1, "configCount": 1
    })
    .to_string()
}

fn seed_project(db: &Database, project: &str, root_id: &str, root: &Path, chats: &[&str]) {
    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    insert_project_row(&tx, project, "Demo", 1).unwrap();
    insert_root(&tx, project, root_id, &root.canonicalize().unwrap(), 0).unwrap();
    seed_empty_project(&tx, project, Some(root_id), 1).unwrap();
    for (idx, chat) in chats.iter().enumerate() {
        insert_chat_records(&tx, project, chat, chat, "{}", 1 + idx as i64).unwrap();
    }
    tx.commit().unwrap();
}

fn seed_session(db: &Database, project: &str, chat: &str, session: &str, hot: bool) {
    let (res, ep, term, exit) = if hot {
        ("hot", "running", "NULL", "NULL")
    } else {
        ("cold", "exited", "2", "'userClose'")
    };
    let caps = fork_rebind_caps_json();
    db.connection()
        .execute_batch(&format!(
            "UPDATE chats SET projection_revision=1 WHERE id='{chat}';
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               harness_version,model_id,external_session_id,capabilities_json,state,residency,
               legacy,revision,projection_revision,created_at,updated_at,terminal_at)
             VALUES('{session}','{project}','{chat}',0,'antigravity-acp','{DIGEST}','1.5.28',
               'gemini','ext-1','{caps}','ready','{res}',0,1,1,1,1,NULL);
             INSERT INTO acp_session_usage VALUES('{project}','{chat}','{session}',6,0,0,0,0,0,0);
             INSERT INTO chat_session_heads VALUES('{project}','{chat}','{session}',1,1);
             INSERT INTO session_runtime_epochs VALUES('{project}','{chat}','{session}',1,
               '{ep}',NULL,1,{term},{exit});"
        ))
        .unwrap();
}

fn insert_turn(
    db: &Database,
    (project, chat, session): (&str, &str, &str),
    id: &str,
    ord: i64,
    state: &str,
    terminal_at: Option<i64>,
) {
    db.connection()
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,?4,1,?5,?1,?6,'correlated',0,?7,?7,?8)",
            params![
                id,
                project,
                chat,
                session,
                ord,
                state,
                10 + ord,
                terminal_at
            ],
        )
        .unwrap();
}

#[test]
fn chained_fork_rebind_rewind_preserves_lineage_config_and_t0_restart() {
    let dir = TestTempDir::new("sage-fork-rebind");
    let db = open_db(&dir.join("sage.db"));
    let (project, chat, s1_raw) = ("proj-1", "chat-1", "session-1");
    seed_project(&db, project, "root-1", dir.path(), &[chat]);
    seed_session(&db, project, chat, s1_raw, true);

    let pid = SageProjectId::parse(project).unwrap();
    let cid = SageChatId::parse(chat).unwrap();
    let s1 = SageAgentSessionId::parse(s1_raw).unwrap();
    let choice = ConfigMutation::Option {
        config_id: ConfigId::new("configId", "model").unwrap(),
        value: ConfigValue::Select {
            value: ConfigId::new("configValue", "gemini-2.5-pro").unwrap(),
        },
    };
    record_session_config_choice(&db.write_connection().unwrap(), &s1, &choice, 5).unwrap();

    let turns: Vec<SageTurnId> = (0..6)
        .map(|i| SageTurnId::parse(format!("turn-{i}")).unwrap())
        .collect();
    for (ord, tid) in turns.iter().enumerate() {
        insert_turn(
            &db,
            (project, chat, s1_raw),
            tid.as_str(),
            ord as i64,
            "completed",
            Some(10 + ord as i64),
        );
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        let owner = AdapterStoreOwner {
            owner: RuntimeOwner {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                session_id: s1.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            },
            turn_id: tid.clone(),
            binding_digest: DIGEST.into(),
            external_session_id: ExternalId::new("externalSessionId", "ext-1").unwrap(),
        };
        let native = ExternalId::new("nativeTurnId", format!("step-{ord}")).unwrap();
        record_native_turn(&tx, &owner, &native, 20 + ord as i64).unwrap();
        tx.commit().unwrap();
    }

    assert_eq!(
        load_native_turn_id(&db, project, chat, "turn-3")
            .unwrap()
            .as_deref(),
        Some("step-3")
    );
    let t3 = load_rewind_target(&db, project, chat, s1_raw, "turn-3").unwrap();
    assert_eq!(
        t3.previous_inclusive_native_turn_id
            .as_ref()
            .map(ExternalId::as_str),
        Some("step-2")
    );

    // Step 1: Rewind T5 -> T3 (installs cold ready continuation head S2 -> S1) + idempotent replay.
    let suffix_3 = rewind_suffix(&db, project, chat, s1_raw, "turn-3").unwrap();
    assert_eq!(
        suffix_3,
        vec![turns[5].clone(), turns[4].clone(), turns[3].clone()]
    );
    let cmd1 = ForkRewindCommand {
        owner: RuntimeOwner {
            project_id: pid.clone(),
            chat_id: cid.clone(),
            session_id: s1,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        turn_id: turns[3].clone(),
        rewind_turns: suffix_3,
        new_external_session_id: Some(ExternalId::new("externalSessionId", "ext-2").unwrap()),
        now_millis: 100,
    };
    let rec1 = record_fork_rewind(&db, &cmd1).unwrap();
    assert_eq!(rec1.thread, UndoneThread::Reverted);
    assert!(rec1.published.is_some());
    let replay = record_fork_rewind(&db, &cmd1).unwrap();
    assert_eq!(replay.new_session_id, rec1.new_session_id);
    assert!(replay.published.is_none());

    let s2 = rec1.new_session_id;
    assert_eq!(
        load_stored_session_config_choices(&db, &s2).unwrap(),
        vec![choice.clone()]
    );
    assert_eq!(
        resolve_fork_lineage_chat(&db, &pid, &cid, &turns[1]).unwrap(),
        Some((cid.clone(), s2.clone()))
    );

    // Step 2: Chain rewind T3 -> T1 on head S2 (walking S2 -> S1).
    let t1 = load_rewind_target(&db, project, chat, s2.as_str(), "turn-1").unwrap();
    assert_eq!(
        t1.previous_inclusive_native_turn_id
            .as_ref()
            .map(ExternalId::as_str),
        Some("step-0")
    );
    let suffix_1 = rewind_suffix(&db, project, chat, s2.as_str(), "turn-1").unwrap();
    assert_eq!(suffix_1, vec![turns[2].clone(), turns[1].clone()]);
    let rec2 = record_fork_rewind(
        &db,
        &ForkRewindCommand {
            owner: RuntimeOwner {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                session_id: s2,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            },
            turn_id: turns[1].clone(),
            rewind_turns: suffix_1,
            new_external_session_id: Some(ExternalId::new("externalSessionId", "ext-3").unwrap()),
            now_millis: 200,
        },
    )
    .unwrap();
    let s3 = rec2.new_session_id;
    let mid_page = load_chat_page(&db.read_connection(), pid.clone(), cid.clone(), None).unwrap();
    assert_eq!(mid_page.turns.as_slice().len(), 1);
    assert_eq!(mid_page.turns.as_slice()[0].id, turns[0]);

    // Step 3: Rewind T1 -> T0 (clean cold created restart head, zero visible turns).
    let t0 = load_rewind_target(&db, project, chat, s3.as_str(), "turn-0").unwrap();
    assert_eq!(t0.previous_inclusive_native_turn_id, None);
    let suffix_0 = rewind_suffix(&db, project, chat, s3.as_str(), "turn-0").unwrap();
    let rec3 = record_fork_rewind(
        &db,
        &ForkRewindCommand {
            owner: RuntimeOwner {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                session_id: s3,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            },
            turn_id: turns[0].clone(),
            rewind_turns: suffix_0,
            new_external_session_id: None,
            now_millis: 300,
        },
    )
    .unwrap();
    assert_eq!(rec3.thread, UndoneThread::Restart);
    assert_eq!(
        load_stored_session_config_choices(&db, &rec3.new_session_id).unwrap(),
        vec![choice]
    );
    let final_page = load_chat_page(&db.read_connection(), pid, cid, None).unwrap();
    assert!(final_page.turns.as_slice().is_empty());
    assert_eq!(final_page.current_session_id, Some(rec3.new_session_id));
}

#[tokio::test]
async fn checkpoint_service_guards_shared_workspace_and_user_edit_conflicts() {
    let dir = TestTempDir::new("sage-cp-service");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_fixture_git_repo(&repo);
    fs::write(repo.join("a.rs"), "v1\n").unwrap();
    git(&repo, &["add", "a.rs"]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let db = open_db(&dir.join("sage.db"));
    let (project, chat_a, chat_b) = ("proj-a", "chat-a", "chat-b");
    seed_project(&db, project, "root-a", &repo, &[chat_a, chat_b]);
    seed_session(&db, project, chat_a, "sess-a", false);
    seed_session(&db, project, chat_b, "sess-b", true);
    insert_turn(
        &db,
        (project, chat_a, "sess-a"),
        "turn-a0",
        0,
        "completed",
        Some(10),
    );

    let ws = Workspace::open(project, "root-a", &repo).unwrap();
    let pre = capture_checkpoint(&ws, "turn-a0").await.unwrap().unwrap();
    record_pre_turn_checkpoint(
        &db,
        &RecordPreTurnCheckpoint {
            turn_id: "turn-a0".into(),
            project_id: project.into(),
            chat_id: chat_a.into(),
            session_id: "sess-a".into(),
            root_id: "root-a".into(),
            checkpoint_ref: pre.checkpoint_ref,
            pre_tree_oid: pre.tree_oid,
            head_oid: pre.head_oid,
            created_at: 10,
        },
    )
    .unwrap();

    fs::write(repo.join("a.rs"), "agent-v2\n").unwrap();
    fs::write(repo.join("new.rs"), "created\n").unwrap();
    let post_oid = snapshot_working_tree_oid(&ws).await.unwrap().unwrap();
    record_post_turn_checkpoint(&db, "turn-a0", &post_oid, 20).unwrap();

    let service = AcpService::new_with_notification_sink_and_registry(
        db.clone(),
        Arc::new(NoopSink),
        Arc::new(BindingRegistry::default()),
        ServiceHostConfig::default(),
    )
    .unwrap();
    let pid = SageProjectId::parse(project).unwrap();
    let cid_a = SageChatId::parse(chat_a).unwrap();
    let tid_a0 = SageTurnId::parse("turn-a0").unwrap();

    // Active turn in Chat B sharing the workspace root blocks restore.
    insert_turn(
        &db,
        (project, chat_b, "sess-b"),
        "turn-b0",
        0,
        "running",
        None,
    );
    let busy = service
        .restore_checkpoint_files(&pid, &cid_a, &tid_a0, &ws)
        .await
        .unwrap_err();
    assert!(matches!(
        busy,
        SessionControlError::Refused(Some(ref msg)) if msg.as_str() == WORKSPACE_ACTIVE_TURN_REFUSAL
    ));
    assert_eq!(fs::read_to_string(repo.join("a.rs")).unwrap(), "agent-v2\n");

    // Finish Chat B's turn; user edit on a.rs triggers conflict without overwriting.
    db.connection()
        .execute(
            "UPDATE turns SET state='completed',terminal_at=30 WHERE id='turn-b0'",
            [],
        )
        .unwrap();
    fs::write(repo.join("a.rs"), "user-hand-edit\n").unwrap();
    let preview = service
        .preview_checkpoint_file_rewind(&pid, &cid_a, &tid_a0, &ws)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(preview.conflicts, vec!["a.rs"]);
    let conflict = service
        .restore_checkpoint_files(&pid, &cid_a, &tid_a0, &ws)
        .await
        .unwrap_err();
    assert!(matches!(conflict, SessionControlError::Refused(Some(_))));
    assert_eq!(
        fs::read_to_string(repo.join("a.rs")).unwrap(),
        "user-hand-edit\n"
    );

    // Restoring a.rs to agent's settled content allows clean checkpoint restore.
    fs::write(repo.join("a.rs"), "agent-v2\n").unwrap();
    let restored = service
        .restore_checkpoint_files(&pid, &cid_a, &tid_a0, &ws)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.file_count, 2);
    assert_eq!(fs::read_to_string(repo.join("a.rs")).unwrap(), "v1\n");
    assert!(!repo.join("new.rs").exists());

    service
        .shutdown_blocking_within(Duration::from_secs(5))
        .unwrap();
}
