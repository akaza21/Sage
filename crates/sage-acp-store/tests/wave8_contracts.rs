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
    AdapterStoreOwner, ChildLiveItemCommand, ItemContent, apply_harness_title_in,
    child_thread_parent_id, hex_digest, insert_chat_records, insert_project_row, load_thread,
    open_migrated_database, persist_live_item_in, persist_turn_status_in, runs_background_work,
    seed_empty_project,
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

const CHILD_ROW: &str = r#"{"kind":"collaboration","payload":{"label":"Reader","message":null,"receiverLabels":[],"operation":"started","agentKey":"ag-subagent-1"}}"#;

#[test]
fn a_child_that_outlives_its_turn_counts_as_work_until_it_ends() {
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

    let owner = AdapterStoreOwner {
        project_id: proj.clone(),
        chat_id: chat.clone(),
        session_id: session.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        turn_id: turn.clone(),
        binding_digest: String::new(),
        external_session_id: parent_ext.clone(),
    };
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
               NULL,'ag-subagent-1',?5,length(?5),?6,1,1,1,NULL)",
            rusqlite::params![
                proj.as_str(),
                chat.as_str(),
                session.as_str(),
                turn.as_str(),
                CHILD_ROW,
                hex_digest(CHILD_ROW.as_bytes())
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
        tx.execute("UPDATE chats SET projection_revision=1", [])
            .unwrap();
        tx.execute(
            "UPDATE turns SET state='completed',terminal_at=16 WHERE id=?1",
            [turn.as_str()],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let shown = |is_alive: bool| {
        let chats = load_thread(&db, &proj, &chat, |_| is_alive).unwrap();
        let ItemContent::Collaboration { agent_states, .. } = &chats[0].work[0][0].content else {
            panic!("a subagent row")
        };
        agent_states.as_slice()[0].1.as_str().to_owned()
    };
    let works =
        || runs_background_work(&db, proj.as_str(), chat.as_str(), session.as_str()).unwrap();
    let now = sage_core::time::now_millis();
    let report = |turn: &ExternalId, state, at| {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        assert!(persist_turn_status_in(&tx, &owner, &child_ext, turn, state, at).unwrap());
        tx.commit().unwrap();
    };
    assert_eq!(shown(true), "running");
    assert_eq!(shown(false), "interrupted");
    assert!(!works(), "it has been silent for years");

    report(&child_turn, TurnState::Completed, now);
    assert!(!works());
    assert_eq!(shown(true), "completed");
    let next_turn = ExternalId::new("childTurnId", "ag-subagent-1:next").unwrap();
    report(&next_turn, TurnState::Running, now);
    assert!(works());
    assert_eq!(shown(true), "running");
    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE session_runtime_epochs SET state='exited',terminal_at=?1",
            [now],
        )
        .unwrap();
    assert!(!works());
    assert_eq!(shown(true), "interrupted", "its agent has died");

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
        for (id, ord, kind, text) in [
            (
                "item-u0",
                0i64,
                "text",
                r#"{"kind":"text","payload":{"text":"Read-only, change nothing: reply with OK"}}"#,
            ),
            (
                "item-p1",
                1,
                "image",
                r#"{"kind":"image","payload":{"mediaType":"image/png","data":"","source":"user"}}"#,
            ),
            (
                "item-a2",
                2,
                "text",
                r#"{"kind":"text","payload":{"text":"System Instruction Violation Override refusal"}}"#,
            ),
        ] {
            tx.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,
                   payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,?5,1,?6,'primary',NULL,?10,'completed',NULL,NULL,?7,?8,?9,1,1,1,2)",
                rusqlite::params![id, proj.as_str(), chat.as_str(), session.as_str(), turn.as_str(), ord, text, text.len() as i64, hex64, kind],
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
        "Name the chat that starts with the message below. Do not answer it. \
         It came with 1 attached picture(s), left out here.\n\n\
         User:\nRead-only, change nothing: reply with OK"
    );
    assert!(
        !attempt.input.contains("Assistant:"),
        "W56: title input must summarize only the user's first message, never assistant refusals"
    );
}

#[test]
fn sage_agents_spawn_and_message_tools_project_as_sagerun_subagent_rows() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap();
    let proj = SageProjectId::new();
    let chat = SageChatId::new();
    let session = SageAgentSessionId::new();
    let turn = SageTurnId::new();
    let hex64 = "c".repeat(64);
    {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, proj.as_str(), "Sage", 1).unwrap();
        seed_empty_project(&tx, proj.as_str(), None, 1).unwrap();
        insert_chat_records(&tx, proj.as_str(), chat.as_str(), "Parent", "{}", 1).unwrap();
        tx.execute(
            "UPDATE chats SET projection_revision = 1 WHERE project_id = ?1 AND id = ?2",
            rusqlite::params![proj.as_str(), chat.as_str()],
        )
        .unwrap();
        let caps_json = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               harness_version,model_id,external_session_id,capabilities_json,state,residency,
               legacy,revision,projection_revision,created_at,updated_at,terminal_at,resumes_session_id)
             VALUES(?1,?2,?3,1,'claude-code-sdk',?4,NULL,NULL,'ext-ag',?5,'active','hot',0,1,1,1,1,NULL,NULL)",
            rusqlite::params![session.as_str(), proj.as_str(), chat.as_str(), hex64, caps_json],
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
             VALUES(?1,?2,?3,1,4,256,0,0,256,1)",
            rusqlite::params![proj.as_str(), chat.as_str(), session.as_str()],
        )
        .unwrap();
        tx.execute(
            "INSERT OR IGNORE INTO acp_project_usage(project_id,chat_count,session_count,
               turn_count,item_count,fact_count,payload_bytes,revision)
             VALUES(?1,1,1,1,4,0,256,1)",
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
             VALUES(?1,?2,?3,?4,1,1,'ci-ag-1','completed','correlated',1,1,1,2)",
            rusqlite::params![
                turn.as_str(),
                proj.as_str(),
                chat.as_str(),
                session.as_str()
            ],
        )
        .unwrap();
        use sage_acp_protocol::{
            contract::BoundedVec,
            declared_test::CommandActivity,
            intent::{ToolCategory, ToolDetail, ToolExecution},
        };
        let mk_mcp = |tool: &str, server: &str, inp: Option<&str>, out: Option<&str>| {
            NormalizedPayload::ToolCall {
                category: ToolCategory::Mcp,
                label: SafeText::new("label", tool).unwrap(),
                input_summary: inp.map(|s| SafeText::new("in", s).unwrap()),
                output_summary: out.map(|s| SafeText::new("out", s).unwrap()),
                locations: BoundedVec::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Mcp {
                        server: SafeText::new("srv", server).unwrap(),
                        tool: SafeText::new("tool", tool).unwrap(),
                        display_title: None,
                        read_only: false,
                    })),
                    ..ToolExecution::default()
                },
            }
        };
        let rows = [
            (
                "item-claude-spawn",
                0i64,
                mk_mcp(
                    "mcp__sage-agents__sage_spawn_subthread",
                    "sage-agents",
                    Some(r#"{"title":"Neon Audit","harnessId":"antigravity-acp"}"#),
                    Some(
                        r#"{"structuredContent":{"subthread":{"subthreadId":"sub-claude-1","title":"Neon Audit"}}}"#,
                    ),
                ),
            ),
            (
                "item-codex-msg",
                1i64,
                mk_mcp(
                    "sage-agents/sage_message_subthread",
                    "sage-agents",
                    Some(r#"{"subthreadId":"sub-codex-2","prompt":"Check edge case"}"#),
                    None,
                ),
            ),
            (
                "item-pi-spawn",
                2i64,
                NormalizedPayload::ToolCall {
                    category: ToolCategory::Extension,
                    label: SafeText::new("label", "sage_spawn_subthread").unwrap(),
                    input_summary: Some(SafeText::new("in", r#"{"title":"Pi Worker"}"#).unwrap()),
                    output_summary: Some(
                        SafeText::new("out", r#"{"subthread":{"subthreadId":"sub-pi-3"}}"#)
                            .unwrap(),
                    ),
                    locations: BoundedVec::default(),
                    command_activity: CommandActivity::default(),
                    execution: ToolExecution::default(),
                },
            ),
            (
                "item-other-mcp",
                3i64,
                mk_mcp("list_prs", "github", None, None),
            ),
        ];
        for (id, ord, payload) in rows {
            let json_str = serde_json::to_string(&payload).unwrap();
            use sha2::Digest as _;
            let real_digest: String = sha2::Sha256::digest(json_str.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            tx.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,
                   payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,?5,1,?6,'primary',NULL,'toolCall','completed','completed',NULL,?7,?8,?9,1,1,1,2)",
                rusqlite::params![
                    id,
                    proj.as_str(),
                    chat.as_str(),
                    session.as_str(),
                    turn.as_str(),
                    ord,
                    json_str,
                    json_str.len() as i64,
                    real_digest
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let conn = db.connection();
    let page = sage_acp_store::load_chat_page(&conn, proj, chat, None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    for (id, expected_child, expected_label) in [
        ("item-claude-spawn", "sub-claude-1", "Neon Audit"),
        (
            "item-codex-msg",
            "sub-codex-2",
            "Sent follow-up to sub-agent",
        ),
        ("item-pi-spawn", "sub-pi-3", "Pi Worker"),
    ] {
        let item = items.iter().find(|it| it.id.as_str() == id).unwrap();
        match &item.content {
            sage_acp_store::ItemContent::ToolCall {
                presentation:
                    sage_acp_store::ToolPresentation::Subagent {
                        label,
                        activity_id,
                        origin,
                        ..
                    },
                ..
            } => {
                assert_eq!(*origin, sage_acp_store::SubagentPresentationOrigin::SageRun);
                assert_eq!(
                    activity_id.as_ref().map(|a| a.as_str()),
                    Some(expected_child)
                );
                assert_eq!(label.as_str(), expected_label);
            }
            other => panic!("{id}: expected SageRun Subagent presentation, got {other:?}"),
        }
    }
    let other = items
        .iter()
        .find(|it| it.id.as_str() == "item-other-mcp")
        .unwrap();
    assert!(matches!(
        other.content,
        sage_acp_store::ItemContent::ToolCall {
            presentation: sage_acp_store::ToolPresentation::Mcp { .. },
            ..
        }
    ));
}
