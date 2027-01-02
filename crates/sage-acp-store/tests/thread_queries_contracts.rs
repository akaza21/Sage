use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::params;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{
    ListedThread, MAX_THREAD_MEMBERS_BATCH_ROOTS, StoreError, ThreadSummaryQuery,
    ThreadSummaryScope, ThreadSummarySort, backfill_thread_summaries_step, count_thread_summaries,
    insert_chat_records, insert_project_row, list_threads, list_threads_in, load_chat_status,
    load_chat_statuses, load_thread, load_thread_members, load_thread_members_batch,
    load_thread_outcome, open_migrated_database, page_thread_summaries, page_thread_summaries_in,
    scale_fixture::{ProjectLayout, ScaleFixtureSpec, build_scale_fixture},
    seed_empty_project, sync_dirty_thread_summaries,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_test_support::temp_dir::TestTempDir;

fn open_mem() -> Database {
    open_migrated_database(
        Path::new(":memory:"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap()
}

fn seed_rich_threads_db() -> Database {
    let db = open_mem();
    let digest = "a".repeat(64);
    let caps = r#"{"schemaVersion":1,"protocolVersion":"v1","newSession":true,"resumeSession":true,"loadSession":true,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
    db.change(|tx| -> sage_core::error::AppResult<()> {
        insert_project_row(tx, "proj-a", "Alpha", 10)?;
        seed_empty_project(tx, "proj-a", None, 10)?;
        insert_project_row(tx, "proj-b", "Beta", 10)?;
        seed_empty_project(tx, "proj-b", None, 10)?;
        tx.execute(
            "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
             VALUES ('root-a','proj-a','/repo/a','/repo/a',0),
                    ('root-b','proj-b','/repo/b','/repo/b',0)",
            [],
        )
        .unwrap();

        // Active root A with side chat + fork + delegated subthread.
        insert_chat_records(tx, "proj-a", "root-a1", "Root A1", "{}", 100)?;
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at,terminal_at)
             VALUES ('sess-a1','proj-a','root-a1',0,'codex-app-server',?1,'ext-a1',?2,'closed','cold',100,100,100)",
            params![digest, caps],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
             VALUES ('proj-a','root-a1','sess-a1',1,'exited',?1,100,100)",
            [&digest],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES ('turn-a1','proj-a','root-a1','sess-a1',1,0,'ia1','completed','correlated',100,100,100)",
            [],
        )
        .unwrap();
        insert_chat_records(
            tx,
            "proj-a",
            "side-a1",
            "Side A1",
            r#"{"parentChatId":"root-a1"}"#,
            110,
        )?;
        insert_chat_records(tx, "proj-a", "fork-a1", "Fork A1", "{}", 120)?;
        tx.execute(
            "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
             VALUES ('proj-a','fork-a1','proj-a','root-a1','sess-a1','turn-a1','nativeFork',120)",
            [],
        )
        .unwrap();
        insert_chat_records(tx, "proj-a", "del-a1", "Delegated A1", "{}", 130)?;
        tx.execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,depth,role,lifecycle,created_at,updated_at)
             VALUES ('del-a1','proj-a','root-a1','root-a1',1,'worker','completed',130,130)",
            [],
        )
        .unwrap();

        // Ephemeral chat (must be excluded).
        insert_chat_records(
            tx,
            "proj-a",
            "eph-a1",
            "Ephemeral",
            r#"{"ephemeral":true}"#,
            140,
        )?;

        // Archived parent with open fork child (fork child MUST appear as active root!).
        insert_chat_records(tx, "proj-a", "arch-parent", "Archived Parent", "{}", 90)?;
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at,terminal_at)
             VALUES ('sess-ap','proj-a','arch-parent',0,'codex-app-server',?1,'ext-ap',?2,'closed','cold',90,90,90)",
            params![digest, caps],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
             VALUES ('proj-a','arch-parent','sess-ap',1,'exited',?1,90,90)",
            [&digest],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES ('turn-ap','proj-a','arch-parent','sess-ap',1,0,'iap','completed','correlated',90,90,90)",
            [],
        )
        .unwrap();
        tx.execute("DELETE FROM chat_tabs WHERE chat_id='arch-parent'", [])
            .unwrap();
        tx.execute("DELETE FROM workbench_tabs WHERE id='arch-parent'", [])
            .unwrap();
        insert_chat_records(tx, "proj-a", "open-orphan-fork", "Orphan Fork", "{}", 150)?;
        tx.execute(
            "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
             VALUES ('proj-a','open-orphan-fork','proj-a','arch-parent','sess-ap','turn-ap','nativeFork',150)",
            [],
        )
        .unwrap();

        // Active root in Project B with pinned tab and failed AuthRequired turn + undone turn.
        insert_chat_records(tx, "proj-b", "root-b1", "Root B1", "{}", 200)?;
        tx.execute("UPDATE workbench_tabs SET pinned=1 WHERE id='root-b1'", [])
            .unwrap();
        tx.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
             VALUES ('sess-b1','proj-b','root-b1',0,'codex-app-server',?1,'ext-b1',?2,'active','hot',200,200)",
            params![digest, caps],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
             VALUES ('proj-b','root-b1','sess-b1',1,'running',?1,200)",
            [&digest],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_session_usage VALUES ('proj-b','root-b1','sess-b1',2,0,0,0,0,0,1)",
            [],
        )
        .unwrap();
        // Visible failed turn 0 with AuthRequired reason, plus undone turn 1.
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES ('turn-b0','proj-b','root-b1','sess-b1',1,0,'i0','failed','correlated',205,205,205),
                    ('turn-b1','proj-b','root-b1','sess-b1',1,1,'i1','completed','correlated',210,210,210)",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,created_at)
             VALUES ('proj-b','root-b1','sess-b1','turn-b0',1,'authRequired',205)",
            [],
        )
        .unwrap();
        let undo_payload = r#"{"turnId":"turn-b1"}"#;
        tx.execute(
            "INSERT INTO session_facts(project_id,chat_id,session_id,sequence,turn_id,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
             VALUES ('proj-b','root-b1','sess-b1',1,'turn-b1','turnUndone',?1,?2,?3,1,215)",
            params![undo_payload, undo_payload.len() as i64, "b".repeat(64)],
        )
        .unwrap();
        let visible_text = r#"{"kind":"text","payload":{"text":"Visible answer"}}"#;
        let undone_text = r#"{"kind":"text","payload":{"text":"Undone answer"}}"#;
        let work_diff = r#"{"kind":"fileChangeDiff","payload":{"resource":{"kind":"resource","resource":{"rootId":"root-b","relativePath":"src/lib.rs"}},"summary":"Edited","additions":3,"deletions":1,"operation":"updated","truncated":false}}"#;
        tx.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
             VALUES ('item-b0','proj-b','root-b1','sess-b1','turn-b0',1,0,'primary','text','completed','e0',?1,?2,?3,205,205,205),
                    ('item-b0-diff','proj-b','root-b1','sess-b1','turn-b0',1,1,'primary','fileChangeDiff','completed','e1',?4,?5,?6,205,205,205),
                    ('item-b1','proj-b','root-b1','sess-b1','turn-b1',1,0,'primary','text','completed','e2',?7,?8,?9,210,210,210)",
            params![
                visible_text,
                visible_text.len() as i64,
                sage_acp_store::hex_digest(visible_text.as_bytes()),
                work_diff,
                work_diff.len() as i64,
                sage_acp_store::hex_digest(work_diff.as_bytes()),
                undone_text,
                undone_text.len() as i64,
                sage_acp_store::hex_digest(undone_text.as_bytes()),
            ],
        )
        .unwrap();

        Ok(())
    })
    .unwrap();
    db
}

/// Contract 1 (#1393): `list_threads(db, Some(&[id]))` matches full `list_threads(db, None)`
/// identically for roots, non-root children, orphan forks of archived parents, ephemeral,
/// missing IDs, and empty slices, using PK/index seeks without full-table scans.
#[test]
fn selective_list_threads_matches_full_query_and_uses_pk_plan() {
    let db = seed_rich_threads_db();
    let full = list_threads(&db, None).unwrap();
    let full_ids: Vec<&str> = full.iter().map(|t| t.thread_id.as_str()).collect();
    assert_eq!(full_ids, vec!["root-b1", "open-orphan-fork", "root-a1"]);

    assert!(list_threads(&db, Some(&[])).unwrap().is_empty());

    let probe_cases = [
        "root-a1",
        "root-b1",
        "open-orphan-fork",
        "side-a1",
        "fork-a1",
        "del-a1",
        "eph-a1",
        "arch-parent",
        "missing-id",
    ];
    for id in probe_cases {
        let selected = list_threads(&db, Some(&[id.to_owned()])).unwrap();
        let expected: Vec<ListedThread> =
            full.iter().filter(|t| t.thread_id == id).cloned().collect();
        assert_eq!(selected, expected, "parity failed for id={id}");
    }

    // Verify selective query does not scan chats/chat_tabs/workbench_tabs.
    let conn = db.read_connection();
    let mut plan_rows = Vec::new();
    let mut stmt = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             WITH RECURSIVE
               requested(id) AS (
                 SELECT DISTINCT value FROM json_each(?1) WHERE typeof(value) = 'text'
               ),
               open_chats(id, project_id, pinned) AS NOT MATERIALIZED (
                 SELECT t.chat_id, t.project_id, w.pinned
                 FROM chat_tabs t
                 JOIN projects p ON p.id = t.project_id AND p.kind IN ('user', 'privateChat')
                 JOIN workbench_tabs w ON w.id = t.tab_id
                 WHERE COALESCE(json_extract(w.metadata_json, '$.ephemeral'), 0) = 0
                   AND NOT EXISTS (SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id = t.chat_id)
               ),
               seed(id, project_id, pinned) AS MATERIALIZED (
                 SELECT o.id, o.project_id, o.pinned
                 FROM requested r
                 JOIN open_chats o ON o.id = r.id
               )
             SELECT id FROM seed",
        )
        .unwrap();
    let mut rows = stmt.query([r#"["root-a1"]"#]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        plan_rows.push(row.get::<_, String>(3).unwrap());
    }
    for detail in &plan_rows {
        assert!(
            !detail.contains("SCAN t")
                && !detail.contains("SCAN chat_tabs")
                && !detail.contains("SCAN workbench_tabs")
                && !detail.contains("SCAN chats"),
            "unexpected full scan in selective plan: {plan_rows:?}"
        );
    }
}

/// Contract 2 (#1394, #1396, #1397): Batched member status loading, cross-project
/// `load_thread_members_batch` (with 128-root bound and missing IDs), and 2-statement
/// `load_thread_outcome` match single-row references while keeping SQL statement count bounded.
#[test]
fn batched_member_status_cross_project_batch_and_outcome_contracts() {
    let db = seed_rich_threads_db();
    let pid_a = SageProjectId::parse("proj-a").unwrap();
    let pid_b = SageProjectId::parse("proj-b").unwrap();

    // Parity between batched load_chat_statuses and single-row load_chat_status.
    let batched_b = load_chat_statuses(
        &db,
        pid_b.clone(),
        vec![
            SageChatId::parse("root-b1").unwrap(),
            SageChatId::parse("missing").unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(batched_b.len(), 1);
    let single_b = load_chat_status(
        &db.read_connection(),
        pid_b.clone(),
        SageChatId::parse("root-b1").unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&batched_b[0]).unwrap(),
        serde_json::to_value(&single_b).unwrap()
    );
    assert!(batched_b[0].latest_turn.as_ref().unwrap().sign_in);

    // Cross-project load_thread_members_batch (#1396).
    let batch = load_thread_members_batch(
        &db,
        &[
            ("proj-a", "root-a1"),
            ("proj-b", "root-b1"),
            ("proj-b", "does-not-exist"),
        ],
    )
    .unwrap();
    assert_eq!(batch.missing_thread_ids, vec!["does-not-exist".to_owned()]);
    assert!(
        batch
            .members
            .iter()
            .any(|m| m.status.chat_id.as_str() == "root-a1")
    );
    assert!(
        batch
            .members
            .iter()
            .any(|m| m.status.chat_id.as_str() == "side-a1")
    );
    assert!(
        batch
            .members
            .iter()
            .any(|m| m.status.chat_id.as_str() == "fork-a1")
    );
    assert!(
        batch
            .members
            .iter()
            .any(|m| m.status.chat_id.as_str() == "del-a1")
    );
    assert!(
        batch
            .members
            .iter()
            .any(|m| m.status.chat_id.as_str() == "root-b1")
    );

    // >128 unique roots rejected atomically with Capacity.
    let too_many_owned: Vec<String> = (0..=MAX_THREAD_MEMBERS_BATCH_ROOTS)
        .map(|i| format!("chat-{i}"))
        .collect();
    let too_many: Vec<(&str, &str)> = too_many_owned
        .iter()
        .map(|id| ("proj-a", id.as_str()))
        .collect();
    assert!(matches!(
        load_thread_members_batch(&db, &too_many),
        Err(StoreError::Capacity {
            resource: "threadMembersBatch",
            ..
        })
    ));

    // #1397: outcome excludes undone turn-b1 and returns visible turn-b0 result + work diff.
    let chat_b1 = SageChatId::parse("root-b1").unwrap();
    let (result, work) = load_thread_outcome(&db, &pid_b, &chat_b1, |_| false).unwrap();
    let result = result.expect("visible assistant answer");
    assert_eq!(result.id.as_str(), "item-b0");
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].len(), 1);
    assert_eq!(work[0][0].id.as_str(), "item-b0-diff");

    let loaded_thread = load_thread(&db, &pid_b, &chat_b1, |_| false).unwrap();
    assert_eq!(loaded_thread.len(), 1);
    assert_eq!(
        loaded_thread[0].result.as_ref().unwrap().id.as_str(),
        "item-b0"
    );

    // Constant SQL statement count for 1 vs 64 thread members (#1394):
    // disabling statement cache + counting AuthAction::Select proves O(1)
    // statements regardless of batch size (exact same count for 1 vs 64!).
    let spec = ScaleFixtureSpec {
        seed: 7,
        root_count: 64,
        archived_pct: 0,
        layout: ProjectLayout::Concentrated,
        include_families: true,
        include_payloads: true,
        include_child_snapshots: false,
        sync_summaries: true,
        batch_size: 64,
    };
    let pid = SageProjectId::parse("proj-00").unwrap();
    let (mem_scale, _) = build_scale_fixture(Path::new(":memory:"), spec).unwrap();
    let mem_roots = list_threads(&mem_scale, None).unwrap();
    let mem_ids_1: Vec<&str> = mem_roots
        .iter()
        .take(1)
        .map(|t| t.thread_id.as_str())
        .collect();
    let mem_ids_64: Vec<&str> = mem_roots
        .iter()
        .take(64)
        .map(|t| t.thread_id.as_str())
        .collect();

    let count_selects = |ids: &[&str]| -> (usize, usize) {
        let counter = Arc::new(AtomicUsize::new(0));
        let cb = Arc::clone(&counter);
        {
            let mut conn = mem_scale.connection();
            conn.set_prepared_statement_cache_capacity(0);
            conn.authorizer(Some(move |ctx: AuthContext<'_>| {
                if matches!(ctx.action, AuthAction::Select) {
                    cb.fetch_add(1, Ordering::Relaxed);
                }
                Authorization::Allow
            }))
            .unwrap();
        }
        let loaded = load_thread_members(&mem_scale, &pid, ids).unwrap();
        {
            let mut conn = mem_scale.connection();
            conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
                .unwrap();
            conn.set_prepared_statement_cache_capacity(64);
        }
        (loaded.len(), counter.load(Ordering::Relaxed))
    };

    let (n1, selects1) = count_selects(&mem_ids_1);
    let (n64, selects64) = count_selects(&mem_ids_64);
    assert!(n1 >= 1 && n64 >= 64);
    assert_eq!(
        selects64, selects1,
        "expected constant SQL statements regardless of member count (1->{selects1}, 64->{selects64})"
    );
    let _ = pid_a;
}

/// Contract 3 (#1426): Keyset-paged active and archived summaries match reference listings
/// with 0 duplicates/omissions across mutations, survive interrupted backfill, and read 0 rows
/// from `items`.
#[test]
fn thread_summary_keyset_paging_parity_interrupted_backfill_and_zero_item_reads() {
    let dir = TestTempDir::new("sage-summary-paging");
    let db_path = dir.join("sage.db");
    let spec = ScaleFixtureSpec {
        seed: 42,
        root_count: 180,
        archived_pct: 50,
        layout: ProjectLayout::Distributed { project_count: 3 },
        include_families: true,
        include_payloads: true,
        include_child_snapshots: false,
        sync_summaries: false,
        batch_size: 64,
    };
    let (db, report) = build_scale_fixture(&db_path, spec).unwrap();
    assert_eq!(report.active_roots, 90);
    assert_eq!(report.archived_roots, 90);

    // Simulate interrupted backfill: force backfill watermark back to incomplete and run
    // 1 partial step (25 rows), then reopen DB and verify page_thread_summaries repairs cleanly.
    db.change(|tx| -> sage_core::error::AppResult<()> {
        tx.execute("DELETE FROM thread_summaries", []).unwrap();
        tx.execute("DELETE FROM thread_summary_dirty", []).unwrap();
        tx.execute(
            "UPDATE thread_summary_backfill_state SET last_chat_id='', completed=0 WHERE singleton=1",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let step1 = backfill_thread_summaries_step(&db, 25).unwrap();
    assert_eq!(step1.processed, 25);
    assert!(!step1.completed);
    drop(db);

    let db = open_migrated_database(
        &db_path,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();

    // Traverse ALL active roots in 50-row pages and assert exact equality with list_threads(None).
    let reference_active = list_threads(&db, None).unwrap();
    let mut paged_active: Vec<ListedThread> = Vec::new();
    let mut cursor = None;
    loop {
        let page = page_thread_summaries(
            &db,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Active,
                project_id: None,
                title_contains: None,
                sort: ThreadSummarySort::UpdatedAt,
                cursor: cursor.clone(),
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(page.total_roots as usize, reference_active.len());
        paged_active.extend(page.rows.iter().map(|r| r.to_listed_thread()));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(paged_active, reference_active);

    // Traverse ALL archived roots in 50-row pages and verify count + zero duplicates.
    let mut archived_ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = page_thread_summaries(
            &db,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Archived,
                project_id: None,
                title_contains: None,
                sort: ThreadSummarySort::UpdatedAt,
                cursor: cursor.clone(),
                limit: 50,
            },
        )
        .unwrap();
        archived_ids.extend(page.rows.into_iter().map(|r| r.chat_id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(archived_ids.len(), 90);
    let unique_archived: std::collections::HashSet<&str> =
        archived_ids.iter().map(String::as_str).collect();
    assert_eq!(unique_archived.len(), 90);
    assert_eq!(
        count_thread_summaries(&db, ThreadSummaryScope::Archived, None).unwrap(),
        90
    );

    // Mutate title, pin, archive one active root, and verify dirty triggers propagate automatically.
    let target = reference_active[0].thread_id.clone();
    db.change(|tx| -> sage_core::error::AppResult<()> {
        tx.execute(
            "UPDATE chats SET title='Renamed Hot', updated_at=updated_at+100000 WHERE id=?1",
            [&target],
        )
        .unwrap();
        tx.execute("UPDATE workbench_tabs SET pinned=1 WHERE id=?1", [&target])
            .unwrap();
        Ok(())
    })
    .unwrap();
    let page0 = page_thread_summaries(&db, &ThreadSummaryQuery::default()).unwrap();
    assert_eq!(page0.rows[0].chat_id, target);
    assert_eq!(page0.rows[0].title, "Renamed Hot");
    assert!(page0.rows[0].pinned);

    // Archive target -> moves from Active to Archived automatically.
    db.change(|tx| -> sage_core::error::AppResult<()> {
        tx.execute("DELETE FROM chat_tabs WHERE chat_id=?1", [&target])
            .unwrap();
        tx.execute("DELETE FROM workbench_tabs WHERE id=?1", [&target])
            .unwrap();
        Ok(())
    })
    .unwrap();
    let flushed = sync_dirty_thread_summaries(&db, 256).unwrap();
    assert!(flushed >= 1);
    let active_after = list_threads(&db, None).unwrap();
    assert!(!active_after.iter().any(|t| t.thread_id == target));
    assert_eq!(
        count_thread_summaries(&db, ThreadSummaryScope::Active, None).unwrap(),
        active_after.len() as u64
    );
    assert_eq!(
        count_thread_summaries(&db, ThreadSummaryScope::Archived, None).unwrap(),
        91
    );

    // Verify ZERO reads from `items` table during paged summary queries via SQLite authorizer!
    let touched_items = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&touched_items);
    let mut conn = db.connection();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| {
        if let AuthAction::Read { table_name, .. } = ctx.action
            && table_name == "items"
        {
            flag.store(true, Ordering::SeqCst);
            return Authorization::Deny;
        }
        Authorization::Allow
    }))
    .unwrap();
    let fast_page = page_thread_summaries_in(&conn, &ThreadSummaryQuery::default()).unwrap();
    conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
        .unwrap();
    assert_eq!(fast_page.rows.len(), 50);
    assert!(
        !touched_items.load(Ordering::SeqCst),
        "paged summary query must never touch items table"
    );
    // Also confirm selective list_threads_in works cleanly on the same connection.
    assert!(list_threads_in(&conn, Some(&[target])).unwrap().is_empty());
}
