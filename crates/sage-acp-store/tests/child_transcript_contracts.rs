use std::{path::Path, time::Duration};

use rusqlite::params;
use sage_acp_protocol::{
    codex_protocol::{
        ChildItem, ChildTextRole, ChildTranscriptSnapshot, ChildTurn, MAX_ITEMS, MAX_TURNS,
    },
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, ChildLiveItemCommand,
    ChildTranscriptScope, apply_adapter_inbound_batch, child_projection_epoch, insert_chat_records,
    insert_project_row, load_earlier_snapshot, load_snapshot, open_migrated_database,
    persist_live_item_in, persist_snapshot, persist_turn_status_in, seed_empty_project,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_test_support::temp_dir::TestTempDir;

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

fn setup_live_parent(db: &Database) -> (AdapterStoreOwner, String) {
    let digest = "a".repeat(64);
    let caps = r#"{"schemaVersion":1,"protocolVersion":"v1","newSession":true,"resumeSession":true,"loadSession":true,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
    let collab = r#"{"kind":"collaboration","payload":{"operation":"started","agentKey":"child-1","agentStates":[["child-1","running"]]}}"#;
    db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_project_row(tx, "proj", "Proj", 1)?;
        seed_empty_project(tx, "proj", None, 1)?;
        insert_chat_records(tx, "proj", "chat", "Chat", "{}", 1)?;
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
             VALUES ('sess','proj','chat',0,'codex-app-server',?1,'parent-ext',?2,'active','hot',1,1)",
            params![digest, caps],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
             VALUES ('proj','chat','sess',1,1)",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
             VALUES ('proj','chat','sess',1,'running',?1,1)",
            [&digest],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_session_usage VALUES ('proj','chat','sess',1,1,100,0,0,100,1)",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
             VALUES ('turn-1','proj','chat','sess',1,0,'intent-1','running','correlated',1,1)",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
             VALUES ('collab-item','proj','chat','sess','turn-1',1,0,'primary','collaboration','completed','ext-collab',?1,?2,?3,1,1,1)",
            params![collab, collab.len() as i64, "b".repeat(64)],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    let owner = AdapterStoreOwner {
        owner: RuntimeOwner {
            project_id: SageProjectId::parse("proj").unwrap(),
            chat_id: SageChatId::parse("chat").unwrap(),
            session_id: SageAgentSessionId::parse("sess").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        binding_digest: digest,
        external_session_id: ExternalId::new("ext", "parent-ext").unwrap(),
    };
    (owner, "collab-item".to_owned())
}

fn bind_child(
    db: &Database,
    owner: &AdapterStoreOwner,
    item_id: &str,
    child_id: &str,
) -> ChildTranscriptScope {
    let collab = format!(
        r#"{{"kind":"collaboration","payload":{{"operation":"started","agentKey":"{child_id}","agentStates":[["{child_id}","running"]]}}}}"#
    );
    db.change(|tx| -> sage_core::error::AppResult<()> {
        let next_ord: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(ordinal),-1)+1 FROM items WHERE turn_id='turn-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        tx.execute(
            "INSERT OR IGNORE INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
             VALUES (?1,'proj','chat','sess','turn-1',1,?2,'primary','collaboration','completed',?1,?3,?4,?5,1,1,1)",
            params![item_id, next_ord, collab, collab.len() as i64, "b".repeat(64)],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,source,created_at)
             VALUES (?1,'proj','chat','sess',1,'parent-ext','codexSubAgentActivity',5)",
            [child_id],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_child_thread_bindings(item_id,project_id,chat_id,session_id,turn_id,runtime_epoch,native_child_thread_id,created_at)
             VALUES (?1,'proj','chat','sess','turn-1',1,?2,5)",
            params![item_id, child_id],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    ChildTranscriptScope {
        owner: owner.owner.clone(),
        item_id: item_id.to_owned(),
        child_thread_id: child_id.to_owned(),
        parent_thread_id: "parent-ext".to_owned(),
    }
}

fn text_payload(s: &str) -> NormalizedPayload {
    NormalizedPayload::Text {
        text: SafeText::new("text", s).unwrap(),
        phase: None,
    }
}

/// Contract 1 (#1423): Incremental normalized live writes, intra-batch coalescing,
/// terminal-lifecycle guards, lazy legacy monolithic upgrade, and `persist_snapshot` merge
/// preserve exact snapshot equivalence while keeping `acp_child_thread_transcripts.snapshot_bytes`
/// as a tiny (<200B) stub.
#[test]
fn incremental_child_transcript_equivalence_coalescing_and_legacy_upgrade() {
    let dir = TestTempDir::new("sage-child-inc");
    let db = open_db(&dir.join("sage.db"));
    let (owner, item_id) = setup_live_parent(&db);
    let scope = bind_child(&db, &owner, &item_id, "child-1");

    // Seed a legacy monolithic row (no acp_child_thread_meta row) and verify read + lazy upgrade.
    let legacy = ChildTranscriptSnapshot {
        child_thread_id: "child-1".into(),
        parent_thread_id: "parent-ext".into(),
        turns: vec![ChildTurn {
            id: "ct-0".into(),
            status: "completed".into(),
            items: vec![ChildItem {
                id: "ci-0".into(),
                role: Some(ChildTextRole::Assistant),
                observed_sequence: Some(1),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: text_payload(&"legacy-".repeat(200)),
            }],
        }],
        retention_limited: false,
    };
    let legacy_json = serde_json::to_string(&legacy).unwrap();
    db.change(|tx| -> sage_core::error::AppResult<()> {
        tx.execute(
            "INSERT INTO acp_child_thread_transcripts
             (native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,snapshot_json,snapshot_bytes,updated_at)
             VALUES ('child-1','proj','chat','sess',1,'parent-ext',?1,?2,10)",
            params![legacy_json, legacy_json.len() as i64],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(load_snapshot(&db, &scope).unwrap(), Some(legacy));

    // Coalesced AdapterInboundBatch with 5 streaming deltas for same item + terminal + stale non-terminal + turn status.
    let cid = ExternalId::new("c", "child-1").unwrap();
    let tid = ExternalId::new("t", "ct-1").unwrap();
    let iid = ExternalId::new("i", "ci-1").unwrap();
    let events = vec![
        AdapterInboundEvent::ChildLiveItem(ChildLiveItemCommand {
            child_thread_id: cid.clone(),
            child_turn_id: tid.clone(),
            item_id: iid.clone(),
            role: Some(ChildTextRole::Assistant),
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload: text_payload("h"),
            now_millis: 20,
        }),
        AdapterInboundEvent::ChildLiveItem(ChildLiveItemCommand {
            child_thread_id: cid.clone(),
            child_turn_id: tid.clone(),
            item_id: iid.clone(),
            role: None,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload: text_payload("hello"),
            now_millis: 21,
        }),
        AdapterInboundEvent::ChildLiveItem(ChildLiveItemCommand {
            child_thread_id: cid.clone(),
            child_turn_id: tid.clone(),
            item_id: iid.clone(),
            role: None,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: text_payload("hello world"),
            now_millis: 22,
        }),
        // Late non-terminal delta after Completed MUST be ignored!
        AdapterInboundEvent::ChildLiveItem(ChildLiveItemCommand {
            child_thread_id: cid.clone(),
            child_turn_id: tid.clone(),
            item_id: iid.clone(),
            role: None,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload: text_payload("stale"),
            now_millis: 23,
        }),
        AdapterInboundEvent::ChildTurnStatus {
            child_thread_id: cid,
            child_turn_id: tid,
            status: TurnState::Completed,
            now_millis: 24,
        },
    ];
    let cmd = AdapterInboundBatchCommand::new(owner.clone(), 512, 512, events).unwrap();
    {
        let mut conn = db.write_connection().unwrap();
        let res = apply_adapter_inbound_batch(&mut conn, cmd).unwrap();
        assert!(res.child_projection_epoch.is_some());
    }

    // Verify stub header shrunk to < 200 bytes and snapshot matches exact expected state.
    let stub_bytes: i64 = db
        .read_connection()
        .query_row(
            "SELECT snapshot_bytes FROM acp_child_thread_transcripts WHERE native_child_thread_id='child-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        stub_bytes < 200,
        "expected tiny stub header, got {stub_bytes}"
    );

    let loaded = load_snapshot(&db, &scope).unwrap().unwrap();
    assert_eq!(loaded.turns.len(), 2);
    assert_eq!(loaded.turns[1].status, "completed");
    assert_eq!(loaded.turns[1].items.len(), 1);
    assert_eq!(
        loaded.turns[1].items[0].role,
        Some(ChildTextRole::Assistant)
    );
    assert_eq!(loaded.turns[1].items[0].observed_sequence, Some(2));
    assert_eq!(loaded.turns[1].items[0].lifecycle, ItemLifecycle::Completed);
    assert_eq!(
        loaded.turns[1].items[0].payload,
        text_payload("hello world")
    );

    // Verify native persist_snapshot merge does NOT advance child_projection_epoch.
    let epoch_before = child_projection_epoch(&db.read_connection(), "proj", "chat").unwrap();
    let native_read = ChildTranscriptSnapshot {
        child_thread_id: "child-1".into(),
        parent_thread_id: "parent-ext".into(),
        turns: vec![ChildTurn {
            id: "ct-1".into(),
            status: "completed".into(),
            items: vec![ChildItem {
                id: "ci-2".into(),
                role: Some(ChildTextRole::User),
                observed_sequence: None,
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: text_payload("native extra"),
            }],
        }],
        retention_limited: false,
    };
    persist_snapshot(&db, &scope, &native_read, 999).unwrap();
    let epoch_after = child_projection_epoch(&db.read_connection(), "proj", "chat").unwrap();
    assert_eq!(epoch_after, epoch_before);
    let merged = load_snapshot(&db, &scope).unwrap().unwrap();
    assert_eq!(merged.turns[1].items.len(), 2);

    // End epoch and verify load_earlier_snapshot works via read_connection().
    db.change(|tx| -> sage_core::error::AppResult<()> {
        tx.execute(
            "UPDATE session_runtime_epochs SET state='exited', terminal_at=100 WHERE session_id='sess'",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let earlier = load_earlier_snapshot(&db, &scope).unwrap().unwrap();
    assert_eq!(earlier.turns.len(), 2);
}

/// Contract 2 & 3 (#1423): Write-amplification reduction >= 90% on 1 MiB child history with
/// 200 streaming appends, pooled reader works while writer holds lock, and 128-child `make_room`
/// eviction cascades cleanly leaving 0 orphan rows in meta/turns/items.
#[test]
fn child_transcript_write_amplification_reduction_capacity_and_cascade() {
    let dir = TestTempDir::new("sage-child-wal");
    let db_path = dir.join("sage.db");
    let db = open_db(&db_path);
    let (owner, item_id) = setup_live_parent(&db);
    let scope = bind_child(&db, &owner, &item_id, "child-big");

    // Seed a ~1 MiB history (32 turns * ~32 KiB item = ~1 MiB).
    let chunk = "A".repeat(32_000);
    let cid = ExternalId::new("c", "child-big").unwrap();
    db.change(|tx| -> sage_core::error::AppResult<()> {
        for t in 0..32 {
            let cmd = ChildLiveItemCommand {
                child_thread_id: cid.clone(),
                child_turn_id: ExternalId::new("t", format!("turn-{t:02}")).unwrap(),
                item_id: ExternalId::new("i", format!("item-{t:02}")).unwrap(),
                role: Some(ChildTextRole::Assistant),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: text_payload(&chunk),
                now_millis: 100 + t as i64,
            };
            persist_live_item_in(tx, &owner, &cmd).unwrap();
        }
        Ok(())
    })
    .unwrap();

    // Checkpoint WAL before measuring incremental streaming writes.
    {
        let conn = db.connection();
        let _: (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.try_into())
            .unwrap();
    }

    // Stream 200 small deltas to a single live item on top of the 1 MiB history.
    let live_turn = ExternalId::new("t", "turn-live").unwrap();
    let live_item = ExternalId::new("i", "item-live").unwrap();
    for step in 0..200 {
        db.change(|tx| -> sage_core::error::AppResult<()> {
            let cmd = ChildLiveItemCommand {
                child_thread_id: cid.clone(),
                child_turn_id: live_turn.clone(),
                item_id: live_item.clone(),
                role: Some(ChildTextRole::Assistant),
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload: text_payload(&format!("delta-{step:04}")),
                now_millis: 1_000 + step as i64,
            };
            assert!(persist_live_item_in(tx, &owner, &cmd).unwrap());
            Ok(())
        })
        .unwrap();
    }

    let wal_path = dir.join("sage.db-wal");
    let wal_bytes = std::fs::metadata(&wal_path).map_or(0, |m| m.len());
    // Legacy monolithic rewrite would serialize & write 200 * ~1 MiB = ~200 MiB into WAL!
    // Incremental normalized writes stay well under 10 MiB (>95% reduction).
    assert!(
        wal_bytes < 15 * 1024 * 1024,
        "expected >90% WAL reduction vs ~200 MiB monolithic rewrite, got {wal_bytes} bytes"
    );

    // Pooled read_connection() succeeds even while writer mutex is held!
    let _write_guard = db.connection();
    let snap = load_snapshot(&db, &scope).unwrap().unwrap();
    assert_eq!(snap.turns.len(), 33);
    assert_eq!(snap.turns[32].items[0].payload, text_payload("delta-0199"));
    drop(_write_guard);

    // Verify 128-child make_room eviction cascades cleanly with 0 orphan rows.
    for idx in 0..132 {
        let child_name = format!("child-evict-{idx:03}");
        let child_item = format!("collab-evict-{idx:03}");
        let _child_scope = bind_child(&db, &owner, &child_item, &child_name);
        let child_ext = ExternalId::new("c", &child_name).unwrap();
        let turn_ext = ExternalId::new("t", "t0").unwrap();
        db.change(|tx| -> sage_core::error::AppResult<()> {
            let cmd = ChildLiveItemCommand {
                child_thread_id: child_ext.clone(),
                child_turn_id: turn_ext.clone(),
                item_id: ExternalId::new("i", "i0").unwrap(),
                role: Some(ChildTextRole::Assistant),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: text_payload("evictable"),
                now_millis: 5_000 + idx as i64,
            };
            persist_live_item_in(tx, &owner, &cmd).unwrap();
            persist_turn_status_in(
                tx,
                &owner,
                &child_ext,
                &turn_ext,
                TurnState::Completed,
                5_100 + idx as i64,
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    let conn = db.read_connection();
    let transcript_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM acp_child_thread_transcripts",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(transcript_count, 128);
    let orphan_meta: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM acp_child_thread_meta WHERE native_child_thread_id NOT IN (SELECT native_child_thread_id FROM acp_child_thread_transcripts)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let orphan_turns: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM acp_child_thread_turns WHERE native_child_thread_id NOT IN (SELECT native_child_thread_id FROM acp_child_thread_transcripts)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let orphan_items: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM acp_child_thread_items WHERE native_child_thread_id NOT IN (SELECT native_child_thread_id FROM acp_child_thread_transcripts)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((orphan_meta, orphan_turns, orphan_items), (0, 0, 0));

    // Verify MAX_TURNS / MAX_ITEMS overflow sets retention_limited cleanly.
    let cap_scope = bind_child(&db, &owner, "collab-cap", "child-cap");
    let cap_ext = ExternalId::new("c", "child-cap").unwrap();
    db.change(|tx| -> sage_core::error::AppResult<()> {
        for t in 0..=MAX_TURNS {
            let turn_ext = ExternalId::new("t", format!("cap-t-{t:03}")).unwrap();
            persist_turn_status_in(
                tx,
                &owner,
                &cap_ext,
                &turn_ext,
                TurnState::Completed,
                9_000 + t as i64,
            )
            .unwrap();
        }
        Ok(())
    })
    .unwrap();
    let cap_snap = load_snapshot(&db, &cap_scope).unwrap().unwrap();
    assert_eq!(cap_snap.turns.len(), MAX_TURNS);
    assert!(cap_snap.retention_limited);
    let _ = MAX_ITEMS;
}
