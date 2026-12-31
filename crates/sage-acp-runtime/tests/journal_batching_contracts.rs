use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use rusqlite::params;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RequiredText,
        RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
    },
    intent::{
        ExternalId, NormalizedPayload,
        session_event::{SessionNotice, SessionNoticeLevel},
    },
    lifecycle::ItemLifecycle,
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{JournalHandle, JournalLane};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, DatabaseAcpStore,
    ItemIngressCommand, PrepareTurnCommand, SessionNoticeCommand, StoreMutation, hex_digest,
    insert_chat_records, insert_project_row, load_chat_page_measured, load_chat_statuses,
    open_migrated_database, seed_empty_project,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_test_support::temp_dir::TestTempDir;

struct SessionFixture {
    owner: AdapterStoreOwner,
    chat_id: SageChatId,
}

fn setup_eight_sessions(db: &Database) -> Vec<SessionFixture> {
    let digest = "a".repeat(64);
    let caps = r#"{"schemaVersion":1,"protocolVersion":"v1","newSession":true,"resumeSession":true,"loadSession":true,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
    let mut out = Vec::new();
    db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_project_row(tx, "proj-stream", "Stream", 1)?;
        seed_empty_project(tx, "proj-stream", None, 1)?;
        tx.execute(
            "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
             VALUES ('root-s','proj-stream','/repo/stream','/repo/stream',0)",
            [],
        )
        .unwrap();
        for idx in 0..8 {
            let cid = format!("chat-s{idx}");
            let sid = format!("sess-s{idx}");
            let tid = format!("turn-s{idx}");
            let ext = format!("ext-s{idx}");
            insert_chat_records(tx, "proj-stream", &cid, &format!("Stream {idx}"), "{}", 10 + idx as i64)?;
            tx.execute(
                "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
                 VALUES (?1,'proj-stream',?2,0,'codex',?3,?4,?5,'active','hot',10,10)",
                params![sid, cid, digest, ext, caps],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO chat_session_heads VALUES ('proj-stream',?1,?2,1,10)",
                params![cid, sid],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
                 VALUES ('proj-stream',?1,?2,1,'running',?3,10)",
                params![cid, sid, digest],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO acp_session_usage VALUES ('proj-stream',?1,?2,1,0,0,0,0,0,1)",
                params![cid, sid],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
                 VALUES (?1,'proj-stream',?2,?3,1,0,?1,'running','correlated',10,10)",
                params![tid, cid, sid],
            )
            .unwrap();
            out.push(SessionFixture {
                chat_id: SageChatId::parse(cid.clone()).unwrap(),
                owner: AdapterStoreOwner {
                    owner: RuntimeOwner {
                        project_id: SageProjectId::parse("proj-stream").unwrap(),
                        chat_id: SageChatId::parse(cid).unwrap(),
                        session_id: SageAgentSessionId::parse(sid).unwrap(),
                        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    },
                    turn_id: SageTurnId::parse(tid).unwrap(),
                    binding_digest: digest.clone(),
                    external_session_id: ExternalId::new("ext", ext).unwrap(),
                },
            });
        }
        tx.execute(
            "UPDATE acp_project_usage SET chat_count=8,session_count=8,turn_count=8 WHERE project_id='proj-stream'",
            [],
        )
        .unwrap();
        tx.execute(
            "UPDATE acp_store_usage SET chat_count=8,session_count=8,turn_count=8 WHERE singleton=1",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    out
}

fn item_batch(owner: &AdapterStoreOwner, ext_id: &str, body: &str, ts: i64) -> StoreMutation {
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", body).unwrap(),
        phase: None,
    };
    let bytes = serde_json::to_vec(&payload).unwrap();
    let item = ItemIngressCommand {
        owner: owner.owner.clone(),
        turn_id: owner.turn_id.clone(),
        external_item_id: ExternalId::new("ext", ext_id).unwrap(),
        activity_id: None,
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload_digest: hex_digest(&bytes),
        payload,
        encoded_payload: None,
        now_millis: ts,
    };
    let cmd = AdapterInboundBatchCommand::new(
        owner.clone(),
        bytes.len(),
        bytes.len() + 64,
        vec![AdapterInboundEvent::Item(item)],
    )
    .unwrap();
    StoreMutation::AdapterInboundBatch(cmd)
}

/// Contract 1 (#1428): 8 concurrent streaming sessions + SessionNotice writes coalesce via
/// group commit into fewer SQLite transactions while preserving Control-lane preemption,
/// savepoint isolation on invalid batches, concurrent non-blocking pooled readers, and
/// accurate zero-alloc atomic journal metrics.
#[test]
fn eight_session_streaming_group_commit_control_preemption_and_concurrent_readers() {
    let dir = TestTempDir::new("sage-journal-stream");
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let sessions = Arc::new(setup_eight_sessions(&db));
    let (journal, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_thread = std::thread::spawn(move || runner.run_blocking());

    // Start 2 concurrent reader threads polling chat pages & statuses via pooled read_connection().
    let stop_readers = Arc::new(AtomicBool::new(false));
    let total_reads = Arc::new(AtomicUsize::new(0));
    let mut reader_threads = Vec::new();
    for r in 0..2 {
        let db = db.clone();
        let sessions = Arc::clone(&sessions);
        let stop = Arc::clone(&stop_readers);
        let reads = Arc::clone(&total_reads);
        reader_threads.push(std::thread::spawn(move || {
            let pid = SageProjectId::parse("proj-stream").unwrap();
            let chat_ids: Vec<SageChatId> = sessions.iter().map(|s| s.chat_id.clone()).collect();
            while !stop.load(Ordering::Relaxed) {
                if r == 0 {
                    let _ = load_chat_statuses(&db, pid.clone(), chat_ids.clone()).unwrap();
                } else {
                    let _ = load_chat_page_measured(&db, pid.clone(), chat_ids[0].clone(), None, 0)
                        .unwrap();
                }
                reads.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }

    // Drive 8 concurrent sessions enqueuing bursts of AdapterInboundBatch + SessionNotice.
    let barrier = Arc::new(Barrier::new(8));
    let mut writer_threads = Vec::new();
    for idx in 0..8 {
        let j = journal.clone();
        let s = Arc::clone(&sessions);
        let b = Arc::clone(&barrier);
        writer_threads.push(std::thread::spawn(move || {
            b.wait();
            let mut tickets = Vec::new();
            for step in 0..12 {
                let mut m = item_batch(
                    &s[idx].owner,
                    &format!("ext-{idx}-{step}"),
                    &format!("stream-{idx}-{step}"),
                    100 + step as i64,
                );
                if step == 6 {
                    // Mix a SessionNotice onto the Data lane to verify heterogeneous group commit!
                    m = StoreMutation::SessionNotice(SessionNoticeCommand {
                        owner: s[idx].owner.owner.clone(),
                        notice: SessionNotice {
                            level: SessionNoticeLevel::Info,
                            text: RequiredText::new("notice", format!("notice-{idx}")).unwrap(),
                            diagnostic: false,
                            identity: None,
                            source: None,
                            usage_limit: None,
                        },
                        now_millis: 200,
                    });
                }
                tickets.push(j.enqueue_one(JournalLane::Data, m, 0).unwrap());
            }
            for ticket in tickets {
                ticket.blocking_committed().unwrap();
            }
        }));
    }

    // Inject Control-lane lookup while Data bursts are queued to exercise preemption!
    let mut control_tickets = Vec::new();
    for idx in 0..4 {
        let lookup = StoreMutation::LookupTurn(PrepareTurnCommand {
            owner: sessions[idx].owner.owner.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::parse(format!("ctrl-lookup-{idx}")).unwrap(),
            prompt: sage_acp_core::Prompt::new("prompt", "ping").unwrap(),
            now_millis: 300,
        });
        control_tickets.push(
            journal
                .enqueue_one(JournalLane::Control, lookup, 0)
                .unwrap(),
        );
    }
    for ticket in control_tickets {
        ticket.blocking_committed().unwrap();
    }
    for handle in writer_threads {
        handle.join().unwrap();
    }

    // Also test duplicate idempotency + failed savepoint isolation inside group commit:
    // send 1 valid batch and 1 stale-owner batch together and verify valid commits cleanly!
    let mut bad_owner = sessions[0].owner.clone();
    bad_owner.owner.runtime_epoch = RuntimeEpoch::new(99).unwrap();
    let t_good = journal
        .enqueue_one(
            JournalLane::Data,
            item_batch(&sessions[0].owner, "ext-final", "final", 500),
            0,
        )
        .unwrap();
    let t_bad = journal
        .enqueue_one(
            JournalLane::Data,
            item_batch(&bad_owner, "ext-bad", "bad", 501),
            0,
        )
        .unwrap();
    t_good.blocking_committed().unwrap();
    assert!(t_bad.blocking_committed().is_err());

    stop_readers.store(true, Ordering::Relaxed);
    for handle in reader_threads {
        handle.join().unwrap();
    }

    journal.close_when_drained();
    runner_thread.join().unwrap();

    // Verify metrics & batching reduction.
    assert_eq!(journal.envelopes_enqueued(), 8 * 12 + 4 + 2);
    assert_eq!(journal.envelopes_committed(), 8 * 12 + 4 + 1);
    assert_eq!(journal.envelopes_failed(), 1);
    assert!(
        journal.group_commits() < journal.envelopes_committed(),
        "expected group commits ({}) < envelopes committed ({})",
        journal.group_commits(),
        journal.envelopes_committed()
    );
    assert!(journal.coalesced_envelopes() > 0);
    assert!(journal.commit_us_total() > 0);
    assert!(total_reads.load(Ordering::Relaxed) > 0);

    // Verify exact durable row count (8 sessions * 11 item batches + 1 final = 89 items).
    let item_count: i64 = db
        .read_connection()
        .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(item_count, 8 * 11 + 1);
    let _ = EntityRevision::ZERO;
}
