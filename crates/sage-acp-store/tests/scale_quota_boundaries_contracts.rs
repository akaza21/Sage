use std::{path::Path, time::Duration};

use rusqlite::params;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::ItemLifecycle,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    ItemIngressCommand, StoreError, apply_item_ingress, hex_digest, insert_chat_records,
    insert_project_row, open_migrated_database,
    scale_fixture::{
        ProjectLayout, ScaleFixtureSpec, build_scale_fixture, open_oversized_fixture_database,
    },
    seed_empty_project,
};
use sage_core::limits::LIMITS;
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_test_support::temp_dir::TestTempDir;

fn open_prod(path: &Path) -> Database {
    open_migrated_database(
        path,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap()
}

/// Contract 1 (#1424): Seeded scale fixtures replay deterministically across identical seeds,
/// vary across distinct seeds, and oversized (>4,096) fixtures are explicitly refused by
/// production `open_migrated_database` while reopening cleanly via the test-only fixture API.
#[test]
fn scale_fixture_determinism_and_oversized_production_refusal() {
    let dir = TestTempDir::new("sage-scale-det");
    let spec_a = ScaleFixtureSpec::full_profile(1337, 64, 50);
    let (_, report_a1) = build_scale_fixture(&dir.join("a1/sage.db"), spec_a).unwrap();
    let (_, report_a2) = build_scale_fixture(&dir.join("a2/sage.db"), spec_a).unwrap();
    let (_, report_b) = build_scale_fixture(
        &dir.join("b/sage.db"),
        ScaleFixtureSpec::full_profile(9001, 64, 50),
    )
    .unwrap();

    assert_eq!(report_a1.total_chats, report_a2.total_chats);
    assert_eq!(report_a1.active_roots, report_a2.active_roots);
    assert_eq!(report_a1.archived_roots, report_a2.archived_roots);
    assert_eq!(report_a1.side_chats, report_a2.side_chats);
    assert_eq!(report_a1.fork_chats, report_a2.fork_chats);
    assert_eq!(report_a1.delegated_chats, report_a2.delegated_chats);
    assert_eq!(report_a1.items, report_a2.items);
    assert_eq!(report_a1.logical_item_bytes, report_a2.logical_item_bytes);
    assert_eq!(report_a1.child_transcripts, report_a2.child_transcripts);
    assert!(report_a1.compressible_item_bytes > 0);
    assert_ne!(report_a1.logical_item_bytes, report_b.logical_item_bytes);

    // Oversized 4,500-root concentrated fixture: test-only open succeeds, production open REFUSES!
    let oversized_path = dir.join("oversized/sage.db");
    let oversized_spec = ScaleFixtureSpec {
        seed: 42,
        root_count: 4_500,
        archived_pct: 90,
        layout: ProjectLayout::Concentrated,
        include_families: false,
        include_payloads: false,
        include_child_snapshots: false,
        sync_summaries: true,
        batch_size: 256,
    };
    let (db, oversized_report) = build_scale_fixture(&oversized_path, oversized_spec).unwrap();
    assert_eq!(oversized_report.root_count, 4_500);
    assert_eq!(oversized_report.archived_roots, 4_050);
    assert_eq!(oversized_report.active_roots, 450);
    drop(db);

    assert!(
        open_migrated_database(
            &oversized_path,
            DatabaseOptions {
                reader_busy_timeout: Duration::from_millis(500),
                storage_limits: StorageLimits::production(),
            },
        )
        .is_err(),
        "production open_migrated_database MUST refuse oversized test fixtures"
    );

    let reopened = open_oversized_fixture_database(&oversized_path).unwrap();
    let count: i64 = reopened
        .read_connection()
        .query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 4_500);
}

/// Contract 2 (#1424): Unmodified production schema (`037`) and store limits enforce exact
/// and plus-one boundaries atomically with zero partial writes across project chats (512/513),
/// global chats including archived (4,096/4,097), item count, item bytes, and shared payload bytes.
#[test]
fn production_quota_boundaries_enforce_exact_and_plus_one_atomically() {
    let db = open_prod(Path::new(":memory:"));
    let max_per_project = LIMITS.durable.chats_per_project as i64;
    let max_global = LIMITS.durable.chats_global as i64;
    assert_eq!(max_per_project, 512);
    assert_eq!(max_global, 4_096);

    // 1. Project chat boundary: 512 succeeds, 513 fails atomically via migration 037 CHECK.
    db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_project_row(tx, "p0", "P0", 1)?;
        seed_empty_project(tx, "p0", None, 1)?;
        for i in 0..max_per_project {
            insert_chat_records(tx, "p0", &format!("p0-c{i}"), "Chat", "{}", i + 1)?;
        }
        tx.execute(
            "UPDATE acp_project_usage SET chat_count=?1 WHERE project_id='p0'",
            [max_per_project],
        )
        .unwrap();
        tx.execute(
            "UPDATE acp_store_usage SET chat_count=?1 WHERE singleton=1",
            [max_per_project],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    use sage_db::error::SqliteResultExt;
    let project_plus_one = db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_chat_records(tx, "p0", "p0-c512", "Overflow", "{}", 999)?;
        tx.execute(
            "UPDATE acp_project_usage SET chat_count=chat_count+1 WHERE project_id='p0'",
            [],
        )
        .db()?;
        Ok(())
    });
    assert!(project_plus_one.is_err());
    let p0_chats: i64 = db
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM chats WHERE project_id='p0'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(p0_chats, max_per_project);

    // 2. Global chat boundary across 9 projects (including archived chats): 4,096 ok, 4,097 atomic fail.
    db.change(|tx| -> sage_core::error::AppResult<()> {
        for p in 1..9 {
            let pid = format!("p{p}");
            insert_project_row(tx, &pid, &pid, 1)?;
            seed_empty_project(tx, &pid, None, 1)?;
            if p < 8 {
                tx.execute(
                    "UPDATE acp_project_usage SET chat_count=?2 WHERE project_id=?1",
                    params![pid, max_per_project],
                )
                .unwrap();
            }
        }
        tx.execute(
            "UPDATE acp_store_usage SET chat_count=?1 WHERE singleton=1",
            [max_global],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    let global_plus_one = db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_chat_records(tx, "p8", "p8-overflow", "Global Overflow", "{}", 999)?;
        tx.execute(
            "UPDATE acp_project_usage SET chat_count=chat_count+1 WHERE project_id='p8'",
            [],
        )
        .db()?;
        tx.execute(
            "UPDATE acp_store_usage SET chat_count=chat_count+1 WHERE singleton=1",
            [],
        )
        .db()?;
        Ok(())
    });
    assert!(global_plus_one.is_err());
    let p8_chats: i64 = db
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM chats WHERE project_id='p8'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(p8_chats, 0);

    // 3. Item count & byte admission boundaries via public apply_item_ingress (exact ok, +1 fails with 0 partial rows).
    let item_cases: &[(&str, &str, i64, i64, i64, i64, i64)] = &[
        (
            "sessionItems",
            "sessionItems",
            LIMITS.durable.items_per_session as i64 - 1,
            0,
            0,
            0,
            0,
        ),
        (
            "globalItems",
            "globalItems",
            0,
            LIMITS.durable.items_global as i64 - 1,
            0,
            0,
            0,
        ),
        (
            "sessionItemBytes",
            "sessionItemBytes",
            0,
            0,
            LIMITS.durable.item_bytes_per_session as i64 - 40,
            0,
            0,
        ),
        (
            "globalItemBytes",
            "globalItemBytes",
            0,
            0,
            0,
            LIMITS.durable.item_bytes_global as i64 - 40,
            0,
        ),
        (
            "globalPayload",
            "sessionPayload",
            0,
            0,
            0,
            0,
            LIMITS.durable.shared_payload_bytes_global as i64 - 260,
        ),
    ];

    for &(label, expected_resource, sess_items, glob_items, sess_bytes, glob_bytes, shared_bytes) in
        item_cases
    {
        let case_db = open_prod(Path::new(":memory:"));
        let digest = "a".repeat(64);
        let caps = r#"{"schemaVersion":1,"protocolVersion":"v1","newSession":true,"resumeSession":true,"loadSession":true,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
        case_db
            .change(|tx| -> sage_core::error::AppResult<()> {
                insert_project_row(tx, "proj", "Proj", 1)?;
                seed_empty_project(tx, "proj", None, 1)?;
                insert_chat_records(tx, "proj", "chat", "Chat", "{}", 1)?;
                tx.execute(
                    "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
                     VALUES ('sess','proj','chat',0,'codex',?1,'ext',?2,'active','hot',1,1)",
                    params![digest, caps],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO chat_session_heads VALUES ('proj','chat','sess',1,1)",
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
                    "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
                     VALUES ('turn','proj','chat','sess',1,0,'intent','running','correlated',1,1)",
                    [],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO acp_session_usage VALUES ('proj','chat','sess',1,?1,?2,0,0,?3,1)",
                    params![sess_items, sess_bytes, shared_bytes],
                )
                .unwrap();
                tx.execute(
                    "UPDATE acp_store_usage SET chat_count=1,session_count=1,turn_count=1,item_count=?1,item_bytes=?2,shared_payload_bytes=?3 WHERE singleton=1",
                    params![glob_items.max(sess_items), glob_bytes.max(sess_bytes), shared_bytes],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let make_cmd = |ext_id: &str, body: &str| {
            let payload = NormalizedPayload::Text {
                text: SafeText::new("text", body).unwrap(),
                phase: None,
            };
            ItemIngressCommand {
                owner: RuntimeOwner {
                    project_id: SageProjectId::parse("proj").unwrap(),
                    chat_id: SageChatId::parse("chat").unwrap(),
                    session_id: SageAgentSessionId::parse("sess").unwrap(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                },
                turn_id: SageTurnId::parse("turn").unwrap(),
                external_item_id: ExternalId::new("ext", ext_id).unwrap(),
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload_digest: hex_digest(&serde_json::to_vec(&payload).unwrap()),
                payload,
                encoded_payload: None,
                now_millis: 10,
            }
        };

        // First tiny payload fits within the exact boundary.
        let overflow_body = "x".repeat(220);
        {
            let mut conn = case_db.write_connection().unwrap();
            apply_item_ingress(&mut conn, make_cmd("fit-1", "a")).unwrap();
            // Second payload crosses the boundary -> atomic rejection with 0 partial writes.
            let err = apply_item_ingress(&mut conn, make_cmd("overflow-2", &overflow_body))
                .expect_err(label);
            assert!(
                matches!(err, StoreError::Capacity { resource, .. } if resource == expected_resource),
                "case {label}: expected Capacity({expected_resource}), got {err:?}"
            );
        }
        let item_count: i64 = case_db
            .read_connection()
            .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            item_count, 1,
            "case {label}: overflow must leave 0 partial rows"
        );
    }
}
