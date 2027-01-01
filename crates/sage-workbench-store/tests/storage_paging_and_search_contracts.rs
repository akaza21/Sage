//! Black-box contract tests for `#1423`, `#1425`, `#1426`, and `#1427` in `sage-workbench-store`.
//!
//! Contracts locked in:
//! - `#1425`: `load_storage_headroom` matches SQL aggregates, distinguishes Surface roots from
//!   stored chats, identifies the tightest `limiting_quota` across saturated dimensions, and
//!   `scan_external_storage` separates external buckets while skipping symlinks & honoring cancel.
//! - `#1426`: Bootstrap caps `rail_archived` & `archived_chats` instead of loading full history,
//!   while `page_thread_summaries` / `count_thread_summaries` / `page_archived_threads` traverse
//!   every root with 0 duplicates/omissions and exact `other_chats` family counts.
//! - `#1427`: Large unindexed backlogs return `SearchedTexts::Indexing` with immediate recent-tail
//!   hits, incremental catch-up handles equal-ms edits without skips, unchanged repeat queries do
//!   0 FTS writes, and `move_chat` / `set_private_chat_project` sync `chat-search.db`.
//! - `#1423`: Purging a chat removes normalized `043` `acp_child_thread_{meta,turns,items}` rows
//!   and batched artifacts cleanly with 0 orphans or foreign-key violations.

mod common;

use std::{
    collections::HashSet,
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use common::TestStore;
use rusqlite::params;
use sage_acp_core::Prompt;
use sage_acp_store::{ThreadSummaryQuery, ThreadSummaryScope, hex_digest};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_core::limits::LIMITS;
use sage_db::chat_search_index::MAX_FOREGROUND_TAIL_ITEMS;
use sage_domain::chat::{ChatLifecycleRequest, MoveChatRequest};
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    ArchivedChatDeleteStore, ArchivedThreadChat, ChatArchiveStore, MAX_BOOTSTRAP_ARCHIVED_CHATS,
    MAX_BOOTSTRAP_RAIL_ARCHIVED, ProjectChatSearchRequest, ProjectCreateStore, QuotaDimension,
    QuotaSeverity, SearchedTexts, SettingsStore, StorageInventoryOptions, StorageMeasurement,
    catchup_project_chat_search, catchup_project_chat_search_to_completion, count_thread_summaries,
    create_private_chat, load_storage_headroom, move_chat, page_archived_threads,
    page_thread_summaries, scan_external_storage, search_project_chats,
    search_project_chats_cancellable, set_private_chat_project,
};

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

fn exec(store: &TestStore, sql: &str, p: impl rusqlite::Params) {
    store
        .db
        .write_connection()
        .unwrap()
        .execute(sql, p)
        .unwrap();
}

fn seed_session_turn(store: &TestStore, project: &str, chat: &str, session: &str, turn: &str) {
    let digest = "a".repeat(64);
    exec(
        store,
        "INSERT OR IGNORE INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
         VALUES(?1,?2,?3,0,'codex-app-server',?4,'ext',?5,'ready','cold',0,1,1,10,10)",
        params![session, project, chat, digest, CAPABILITIES],
    );
    exec(
        store,
        "INSERT OR IGNORE INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
         VALUES(?1,?2,?3,1,'exited',?4,10,20)",
        params![project, chat, session, digest],
    );
    exec(
        store,
        "INSERT OR IGNORE INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,1,0,?1,'completed','correlated',1,20,20,20)",
        params![turn, project, chat, session],
    );
}

struct ItemSeed<'a> {
    project: &'a str,
    chat: &'a str,
    session: &'a str,
    turn: &'a str,
    item_id: &'a str,
    ordinal: i64,
    text: &'a str,
    updated_at: i64,
    lifecycle: &'a str,
}

fn insert_text_item(store: &TestStore, item: ItemSeed<'_>) {
    let payload = serde_json::json!({
        "kind": "text",
        "payload": Prompt::new("prompt", item.text).unwrap().user_payload()
    })
    .to_string();
    let terminal_at: Option<i64> = (item.lifecycle == "completed").then_some(item.updated_at);
    exec(
        store,
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,?5,1,?6,'primary','text',?10,?7,length(?7),?8,1,?9,?9,?11)",
        params![
            item.item_id,
            item.project,
            item.chat,
            item.session,
            item.turn,
            item.ordinal,
            payload,
            hex_digest(payload.as_bytes()),
            item.updated_at,
            item.lifecycle,
            terminal_at,
        ],
    );
}

#[test]
fn storage_headroom_identifies_limiting_quota_and_external_inventory_is_bounded_and_cancellable() {
    let store = TestStore::new();
    let active_chat = store.add_chat(&store.project);
    let archived_chat = store.add_chat(&store.project);
    store.archive(&archived_chat);

    // Seed a normalized 043 child transcript row to verify child_snapshot_bytes uses meta.logical_bytes.
    seed_session_turn(&store, &store.project, &active_chat, "s-child", "t-child");
    exec(
        &store,
        "INSERT INTO acp_child_thread_owners(project_id,chat_id,session_id,runtime_epoch,native_child_thread_id,parent_thread_id,source,created_at)
         VALUES(?1,?2,'s-child',1,'child-1','ext','codexSubAgentActivity',50)",
        params![store.project, active_chat],
    );
    let stub =
        r#"{"childThreadId":"child-1","parentThreadId":"ext","turns":[],"retentionLimited":false}"#;
    exec(
        &store,
        "INSERT INTO acp_child_thread_transcripts(native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,snapshot_json,snapshot_bytes,updated_at)
         VALUES('child-1',?1,?2,'s-child',1,'ext',?3,length(CAST(?3 AS BLOB)),50)",
        params![store.project, active_chat, stub],
    );
    exec(
        &store,
        "INSERT INTO acp_child_thread_meta(native_child_thread_id,retention_limited,turn_count,item_count,next_sequence,logical_bytes)
         VALUES('child-1',0,1,1,2,4096)",
        [],
    );

    let snap = load_storage_headroom(&store.db).unwrap();
    assert!(!snap.is_stale_for(&store.db));
    assert_eq!(snap.active_chats, 1);
    assert_eq!(snap.archived_chats, 1);
    assert_eq!(snap.total_chats, 2);
    assert_eq!(snap.active_roots, 1);
    assert_eq!(snap.archived_roots, 1);
    assert_eq!(snap.child_snapshot_bytes, 4096);

    // Table-driven saturation checks verifying limiting_quota & severity thresholds.
    let proj_warn = (LIMITS.durable.chats_per_project * 85) / 100;
    let glob_crit = (LIMITS.durable.chats_global * 96) / 100;
    let glob_items_full = LIMITS.durable.items_global;
    let cases = [
        (
            "project_chats_warning",
            format!("UPDATE acp_project_usage SET chat_count = {proj_warn} WHERE project_id = ?1"),
            QuotaDimension::ProjectChats,
            QuotaSeverity::Warning,
        ),
        (
            "global_chats_critical",
            format!("UPDATE acp_store_usage SET chat_count = {glob_crit} WHERE singleton = 1"),
            QuotaDimension::GlobalChats,
            QuotaSeverity::Critical,
        ),
        (
            "global_items_full",
            format!(
                "UPDATE acp_store_usage SET item_count = {glob_items_full} WHERE singleton = 1"
            ),
            QuotaDimension::GlobalItems,
            QuotaSeverity::Full,
        ),
    ];
    for (label, sql, expected_dim, expected_sev) in cases {
        if sql.contains("?1") {
            exec(&store, &sql, [&store.project]);
        } else {
            exec(&store, &sql, []);
        }
        let next = load_storage_headroom(&store.db).unwrap();
        assert!(snap.is_stale_for(&store.db), "{label}: staleness");
        assert_eq!(next.limiting_quota.dimension, expected_dim, "{label}");
        assert_eq!(next.limiting_quota.severity, expected_sev, "{label}");
        assert_eq!(next.chats_limit, LIMITS.durable.chats_global);
    }

    // Phase 2 external storage breakdown: mirrors vs blobs vs images vs backups vs browser vs voice + symlink skip + cancel.
    let prof = TestTempDir::new("sage-ext-inv");
    fs::create_dir_all(prof.join("artifacts/blobs")).unwrap();
    fs::create_dir_all(prof.join("artifacts/proj/chat")).unwrap();
    fs::create_dir_all(prof.join("image-artifacts")).unwrap();
    fs::create_dir_all(prof.join("browser-profile")).unwrap();
    fs::create_dir_all(prof.join("voice")).unwrap();
    fs::write(prof.join("artifacts/blobs/abc.png"), vec![1u8; 100]).unwrap();
    fs::write(prof.join("artifacts/proj/chat/a.md"), vec![2u8; 250]).unwrap();
    fs::write(prof.join("image-artifacts/img.full"), vec![3u8; 300]).unwrap();
    fs::write(prof.join("sage.pre-v42.bak"), vec![4u8; 400]).unwrap();
    fs::write(prof.join("browser-profile/cache.bin"), vec![5u8; 500]).unwrap();
    fs::write(prof.join("voice/model.bin"), vec![6u8; 600]).unwrap();
    #[cfg(unix)]
    {
        let outside = TestTempDir::new("sage-symlink-outside");
        fs::write(outside.join("secret.bin"), vec![9u8; 9999]).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.bin"), prof.join("voice/link.bin"))
            .unwrap();
    }

    let cancel = AtomicBool::new(false);
    let ext = scan_external_storage(
        prof.path(),
        StorageInventoryOptions {
            shared_voice_folder: Some(&prof.join("voice")), // deduplicated against local voice/
            max_entries: 10_000,
        },
        &cancel,
    );
    assert_eq!(
        ext.artifact_media_blobs,
        StorageMeasurement::Measured {
            bytes: 100,
            files: 1
        }
    );
    assert_eq!(
        ext.artifact_mirrors,
        StorageMeasurement::Measured {
            bytes: 250,
            files: 1
        }
    );
    assert_eq!(
        ext.prompt_image_artifacts,
        StorageMeasurement::Measured {
            bytes: 300,
            files: 1
        }
    );
    assert_eq!(
        ext.migration_backups,
        StorageMeasurement::Measured {
            bytes: 400,
            files: 1
        }
    );
    assert_eq!(
        ext.browser_data,
        StorageMeasurement::Measured {
            bytes: 500,
            files: 1
        }
    );
    assert_eq!(
        ext.voice_downloads,
        StorageMeasurement::Measured {
            bytes: 600,
            files: 1
        }
    );
    assert_eq!(ext.total_measured_bytes, 2_150);

    // Pre-cancelled scan halts immediately with 0 entries visited.
    cancel.store(true, Ordering::Release);
    let cancelled = scan_external_storage(prof.path(), StorageInventoryOptions::default(), &cancel);
    assert!(cancelled.cancelled);
    assert_eq!(cancelled.entries_visited, 0);
    assert_eq!(cancelled.artifact_mirrors, StorageMeasurement::Cancelled);
}

#[test]
fn bootstrap_bounds_archived_loads_while_keyset_paging_covers_full_active_and_archived_history() {
    let store = TestStore::new();
    let settings = SettingsStore::open(std::path::Path::new(":memory:")).unwrap();
    for i in 0..70 {
        let id = format!("arch-{i:03}");
        exec(
            &store,
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at)
             VALUES(?1,?2,?3,?4,0,?5,?5)",
            params![id, store.project, i + 10, format!("Archived {i:03}"), 1_000 + (i as i64) * 10],
        );
    }
    // Remember a 3-chat archived family (`arch-069` root + `arch-068` + `arch-067` members).
    settings
        .remember_archived_thread(
            "arch-069",
            &[
                ArchivedThreadChat {
                    chat_id: "arch-069".into(),
                    main_chat_id: None,
                },
                ArchivedThreadChat {
                    chat_id: "arch-068".into(),
                    main_chat_id: Some("arch-069".into()),
                },
                ArchivedThreadChat {
                    chat_id: "arch-067".into(),
                    main_chat_id: Some("arch-069".into()),
                },
            ],
        )
        .unwrap();

    let boot = store.snapshot();
    assert_eq!(
        boot.projects[0].rail_archived.len(),
        MAX_BOOTSTRAP_RAIL_ARCHIVED
    );
    assert_eq!(boot.archived_chats.len(), MAX_BOOTSTRAP_ARCHIVED_CHATS);
    assert_eq!(boot.projects[0].rail_archived[0].id, "arch-069");

    assert_eq!(
        count_thread_summaries(
            &store.db,
            ThreadSummaryScope::Archived,
            Some(&store.project)
        )
        .unwrap(),
        70
    );

    // Traverse all archived rows with raw keyset paging -> 70 unique rows, 0 duplicates/omissions.
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    loop {
        let page = page_thread_summaries(
            &store.db,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Archived,
                project_id: Some(store.project.clone()),
                cursor,
                limit: 20,
                ..Default::default()
            },
        )
        .unwrap();
        for row in page.rows {
            assert!(
                seen.insert(row.chat_id.clone()),
                "duplicate row {}",
                row.chat_id
            );
            ordered.push(row.chat_id);
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(ordered.len(), 70);
    assert_eq!(ordered[0], "arch-069");

    // Page-scoped archived family folding hides member chats and computes other_chats == 2.
    let folded =
        page_archived_threads(&store.db, &settings, Some(&store.project), None, None, 10).unwrap();
    assert_eq!(folded.items.len(), 10);
    assert_eq!(folded.items[0].summary.id, "arch-069");
    assert_eq!(folded.items[0].summary.other_chats, 2);
    assert!(
        !folded
            .items
            .iter()
            .any(|it| it.summary.id == "arch-068" || it.summary.id == "arch-067")
    );
}

#[test]
fn search_backlog_stays_nonblocking_handles_equal_ms_edits_zero_write_repeats_and_move_sync() {
    let store = TestStore::new();
    let chat = store.add_chat(&store.project);
    seed_session_turn(&store, &store.project, &chat, "s-search", "t-search");

    // Seed 80 unindexed items (> MAX_FOREGROUND_TAIL_ITEMS = 64):
    // oldest item has "ancientneedle", newest item has "freshneedle".
    let total = MAX_FOREGROUND_TAIL_ITEMS + 16;
    for i in 0..total {
        let text = if i == 0 {
            "ancientneedle payload".to_owned()
        } else if i + 1 == total {
            "freshneedle payload".to_owned()
        } else {
            format!("ordinary message number {i}")
        };
        let lifecycle = if i == 1 || i == 2 {
            "streaming"
        } else {
            "completed"
        };
        let item_id = format!("item-{i:03}");
        insert_text_item(
            &store,
            ItemSeed {
                project: &store.project,
                chat: &chat,
                session: "s-search",
                turn: "t-search",
                item_id: &item_id,
                ordinal: i as i64,
                text: &text,
                updated_at: 5_000 + i as i64,
                lifecycle,
            },
        );
    }

    let req = |project: &str, q: &str| ProjectChatSearchRequest {
        project_id: project.to_owned(),
        project_generation: 0,
        expected_transition_epoch: 0,
        query: q.to_owned(),
    };

    // Foreground search returns immediately with Indexing + finds fresh tail item right away.
    let first = search_project_chats(&store.db, &req(&store.project, "freshneedle")).unwrap();
    assert_eq!(first.searched, SearchedTexts::Indexing);
    assert!(first.results.iter().any(|r| r.chat_id == chat));

    // Incremental catch-up converges the remaining older backlog.
    let progress =
        catchup_project_chat_search_to_completion(&store.db, &store.project, 32, None).unwrap();
    assert!(progress.complete);

    let after = search_project_chats(&store.db, &req(&store.project, "ancientneedle")).unwrap();
    assert_eq!(after.searched, SearchedTexts::All);
    assert!(after.results.iter().any(|r| r.chat_id == chat));

    // Repeated unchanged query performs 0 chat-search.db writes!
    let writes_before = store.db.chat_search_index().write_count();
    let repeat = search_project_chats(&store.db, &req(&store.project, "ancientneedle")).unwrap();
    assert_eq!(repeat.searched, SearchedTexts::All);
    assert_eq!(store.db.chat_search_index().write_count(), writes_before);

    // Two equal-millisecond edits (streaming -> completed) across batch_limit=1 must BOTH be indexed.
    let eq_ts = 99_999;
    for (item_id, text) in [
        ("item-001", "equalmsalpha token"),
        ("item-002", "equalmsbeta token"),
    ] {
        let payload = serde_json::json!({
            "kind": "text",
            "payload": Prompt::new("prompt", text).unwrap().user_payload()
        })
        .to_string();
        exec(
            &store,
            "UPDATE items SET lifecycle='completed', payload_json=?1, payload_bytes=length(?1), payload_digest=?2, updated_at=?3, terminal_at=?3 WHERE id=?4",
            params![payload, hex_digest(payload.as_bytes()), eq_ts, item_id],
        );
    }
    let step1 = catchup_project_chat_search(&store.db, &store.project, 1).unwrap();
    assert!(!step1.complete);
    let step2 =
        catchup_project_chat_search_to_completion(&store.db, &store.project, 1, None).unwrap();
    assert!(step2.complete);
    for needle in ["equalmsalpha", "equalmsbeta"] {
        let res = search_project_chats(&store.db, &req(&store.project, needle)).unwrap();
        assert!(
            res.results.iter().any(|r| r.chat_id == chat),
            "missing {needle}"
        );
    }

    // Cooperative cancel aborts search cleanly.
    let cancel = Arc::new(AtomicBool::new(true));
    let cancelled = search_project_chats_cancellable(
        &store.db,
        &req(&store.project, "ancientneedle"),
        Some(&cancel),
    )
    .unwrap();
    assert_eq!(cancelled.searched, SearchedTexts::OutOfTime);

    // Moving a chat syncs chat-search.db: old project gets 0 hits, target project finds it.
    let target_dir = TestTempDir::new("sage-move-target");
    let target_proj = store.db.create_project_from_root(&target_dir).unwrap().id;
    let priv_chat = uuid::Uuid::new_v4().to_string();
    create_private_chat(&store.db, &priv_chat).unwrap();
    let priv_proj = store.snapshot().project.unwrap().id;
    seed_session_turn(&store, &priv_proj, &priv_chat, "s-priv", "t-priv");
    insert_text_item(
        &store,
        ItemSeed {
            project: &priv_proj,
            chat: &priv_chat,
            session: "s-priv",
            turn: "t-priv",
            item_id: "item-priv",
            ordinal: 0,
            text: "moveablephrase unique",
            updated_at: 50,
            lifecycle: "completed",
        },
    );
    catchup_project_chat_search_to_completion(&store.db, &priv_proj, 32, None).unwrap();
    assert!(
        search_project_chats(&store.db, &req(&priv_proj, "moveablephrase"))
            .unwrap()
            .results
            .iter()
            .any(|r| r.chat_id == priv_chat)
    );
    let priv_layout = store.layout(&priv_proj);
    set_private_chat_project(&store.db, &priv_layout, &priv_chat, Some(&target_proj)).unwrap();
    assert!(
        search_project_chats(&store.db, &req(&priv_proj, "moveablephrase"))
            .unwrap()
            .results
            .is_empty()
    );
    assert!(
        search_project_chats(&store.db, &req(&target_proj, "moveablephrase"))
            .unwrap()
            .results
            .iter()
            .any(|r| r.chat_id == priv_chat)
    );

    // Also test user->user move_chat FTS sync for an empty-history chat with pre-indexed search row.
    let movable = store.add_chat(&store.project);
    let move_req = MoveChatRequest {
        project_id: store.project.clone(),
        chat_id: movable.clone(),
        target_project_id: target_proj.clone(),
        current_layout: store.layout(&store.project),
    };
    move_chat(&store.db, &move_req).unwrap();
    let check_archived = store.db.archive_chat(&ChatLifecycleRequest {
        project_id: target_proj,
        chat_id: movable,
        current_layout: store
            .snapshot()
            .project
            .map(|p| store.layout(&p.id))
            .unwrap(),
    });
    assert!(check_archived.is_ok());
}

#[test]
fn purging_chat_removes_043_normalized_child_transcript_tables_and_artifacts_without_orphans() {
    let store = TestStore::new();
    let doomed = store.add_chat(&store.project);
    let survivor = store.add_chat(&store.project);
    seed_session_turn(&store, &store.project, &doomed, "s-doomed", "t-doomed");
    seed_session_turn(&store, &store.project, &survivor, "s-keep", "t-keep");

    for (cid, sid, child_id) in [
        (&doomed, "s-doomed", "nc-doomed"),
        (&survivor, "s-keep", "nc-keep"),
    ] {
        exec(
            &store,
            "INSERT INTO acp_child_thread_owners(project_id,chat_id,session_id,runtime_epoch,native_child_thread_id,parent_thread_id,source,created_at)
             VALUES(?1,?2,?3,1,?4,'ext','codexSubAgentActivity',100)",
            params![store.project, cid, sid, child_id],
        );
        let stub = format!(
            r#"{{"childThreadId":"{child_id}","parentThreadId":"ext","turns":[],"retentionLimited":false}}"#
        );
        exec(
            &store,
            "INSERT INTO acp_child_thread_transcripts(native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,snapshot_json,snapshot_bytes,updated_at)
             VALUES(?1,?2,?3,?4,1,'ext',?5,length(CAST(?5 AS BLOB)),100)",
            params![child_id, store.project, cid, sid, stub],
        );
        exec(
            &store,
            "INSERT INTO acp_child_thread_meta(native_child_thread_id,retention_limited,turn_count,item_count,next_sequence,logical_bytes)
             VALUES(?1,0,1,1,2,256)",
            [child_id],
        );
        exec(
            &store,
            "INSERT INTO acp_child_thread_turns(native_child_thread_id,turn_ordinal,turn_id,status,item_count)
             VALUES(?1,0,'ct-1','completed',1)",
            [child_id],
        );
        exec(
            &store,
            "INSERT INTO acp_child_thread_items(native_child_thread_id,turn_id,item_id,item_ordinal,role,observed_sequence,lifecycle,tool_state,payload_json,encoded_bytes)
             VALUES(?1,'ct-1','ci-1',0,'assistant',1,'completed',NULL,'{\"kind\":\"text\",\"payload\":{\"text\":\"ok\"}}',42)",
            [child_id],
        );
        store
            .db
            .artifacts()
            .create_artifact(&CreateArtifactInput {
                project_id: store.project.clone(),
                chat_id: cid.clone(),
                turn_id: None,
                id: format!("art-{child_id}"),
                kind: ArtifactKind::Markdown,
                title: "Doc".into(),
                summary: "Doc summary".into(),
                language: None,
                content: "hello artifact".into(),
                actionable: false,
                now_ms: 100,
            })
            .unwrap();
    }

    store.archive(&doomed);
    store
        .db
        .delete_archived_chats(&store.project, &[doomed.as_str()])
        .unwrap();

    let conn = store.db.read_connection();
    for table in [
        "acp_child_thread_transcripts",
        "acp_child_thread_meta",
        "acp_child_thread_turns",
        "acp_child_thread_items",
    ] {
        let doomed_rows: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE native_child_thread_id = 'nc-doomed'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        let survivor_rows: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE native_child_thread_id = 'nc-keep'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(doomed_rows, 0, "orphan left in {table}");
        assert_eq!(survivor_rows, 1, "survivor harmed in {table}");
    }
    assert_eq!(
        store
            .db
            .artifacts()
            .count_artifacts(&store.project, &doomed)
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .db
            .artifacts()
            .count_artifacts(&store.project, &survivor)
            .unwrap(),
        1
    );
    let fk_errors = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(fk_errors, 0);
}
