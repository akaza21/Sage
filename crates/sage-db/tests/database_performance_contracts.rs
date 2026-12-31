//! Black-box contract tests for Database write_generation (#1408), WAL reuse & contention
//! metrics (#1428), physical snapshots (#1425), and coalesced shutdown checkpointing (#1443).
//!
//! Contracts locked in:
//! 1. `write_generation()` increments monotonically on committed writes and stays unchanged
//!    on reads or rolled-back transactions; `DbMetrics` and `PhysicalDbSnapshot` report live
//!    per-phase timings and page/freelist counts without locking the writer unnecessarily.
//! 2. Reusable WAL files at or above `checkpoint_bytes` do not thrash `PASSIVE` checkpoints
//!    on subsequent small writes, while exceeding `wal_hard_bytes` still triggers a fail-closed
//!    `ResourceLimit` hard stop that recovers cleanly once pinning readers release.
//! 3. `checkpoint_and_close_within` drains active pooled readers before truncating WAL across
//!    `sage.db` and all sidecars, leaves 0-byte `-wal` files, and coalesces duplicate calls.

use std::path::Path;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_core::error::{AppError, AppResult};
use sage_db::chat_search_index::IndexedChatItem;
use sage_db::database::{Database, DatabaseOptions, PathAnchor};
use sage_db::physical_storage::StorageLimits;
use sage_db::provider_usage::TurnSpendInput;

#[derive(Debug)]
struct Unanchored;

impl PathAnchor for Unanchored {
    fn verify_path(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }
}

fn open_fixture_db(
    dir: &sage_test_support::temp_dir::TestTempDir,
    limits: StorageLimits,
) -> Database {
    let path = dir.join("sage.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE kv(id INTEGER PRIMARY KEY, body TEXT NOT NULL);")
        .unwrap();
    Database::open(
        &path,
        conn,
        Unanchored,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(250),
            storage_limits: limits,
        },
    )
    .unwrap()
}

#[test]
fn write_generation_metrics_and_physical_snapshot_track_mutations_and_reads() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-db-gen-metrics");
    let db = open_fixture_db(&dir, StorageLimits::production());
    assert_eq!(db.write_generation(), 0);

    // Read-only query does not advance write_generation.
    {
        let reader = db.read_connection();
        let count: i64 = reader
            .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    assert_eq!(db.write_generation(), 0);

    // Rolled-back change does not advance write_generation.
    let rollback: AppResult<()> = db.change(|tx| {
        tx.execute("INSERT INTO kv(id, body) VALUES (1, 'rolled-back')", [])
            .unwrap();
        Err(AppError::InvalidRequest("abort".into()))
    });
    assert!(rollback.is_err());
    assert_eq!(db.write_generation(), 0);

    // Committed change advances write_generation by 1.
    db.change::<_, AppError>(|tx| {
        tx.execute("INSERT INTO kv(id, body) VALUES (1, 'committed')", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(db.write_generation(), 1);

    // Direct mutating WriteConnection drop advances write_generation; read-only WriteConnection does not.
    {
        let conn = db.write_connection().unwrap();
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0))
            .unwrap();
    }
    assert_eq!(db.write_generation(), 1);
    {
        let conn = db.write_connection().unwrap();
        conn.execute("INSERT INTO kv(id, body) VALUES (2, 'direct')", [])
            .unwrap();
    }
    assert_eq!(db.write_generation(), 2);

    let metrics = db.metrics_snapshot();
    assert!(metrics.read_acquires >= 1);
    assert!(metrics.write_acquires >= 3);
    assert_eq!(metrics.commits, 1);

    let phys = db.physical_snapshot().unwrap();
    assert!(phys.page_size >= 512);
    assert!(phys.page_count >= 1);
    assert_eq!(phys.allocated_db_bytes(), phys.page_size * phys.page_count);
    assert_eq!(
        phys.used_db_bytes() + phys.freelist_bytes(),
        phys.allocated_db_bytes()
    );
}

#[test]
fn reusable_wal_does_not_thrash_checkpoints_and_hard_stop_recovers_after_reader_release() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-db-wal-reuse");
    let limits = StorageLimits::fixture(16 * 1024 * 1024, 64 * 1024, 256 * 1024);
    let db = open_fixture_db(&dir, limits);
    let wal_path = dir.join("sage.db-wal");

    // Pin WAL with a pooled reader running an open read transaction so `-wal` grows past 64 KiB.
    let pinner = db.try_pooled_read_connection().unwrap();
    pinner
        .execute_batch("BEGIN; SELECT COUNT(*) FROM kv;")
        .unwrap();
    let payload = "x".repeat(4_000);
    let mut id = 1i64;
    while std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) < 80 * 1024 {
        db.change::<_, AppError>(|tx| {
            tx.execute("INSERT INTO kv(id, body) VALUES (?1, ?2)", (id, &payload))
                .unwrap();
            Ok(())
        })
        .unwrap();
        id += 1;
    }
    pinner.execute_batch("COMMIT;").unwrap();
    drop(pinner);

    // One write runs a clean PASSIVE checkpoint (log == checkpointed); `-wal` stays reusable >= 64 KiB.
    db.change::<_, AppError>(|tx| {
        tx.execute("INSERT INTO kv(id, body) VALUES (?1, 'clean')", (id,))
            .unwrap();
        Ok(())
    })
    .unwrap();
    id += 1;
    let wal_len_after_clean = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert!(wal_len_after_clean >= 64 * 1024);

    // Small writes fitting inside the reusable WAL must trigger 0 PASSIVE checkpoints,
    // and a 100-write burst must never thrash checkpoints on every write (old behavior: 200).
    db.metrics().reset();
    for step in 0..100 {
        db.change::<_, AppError>(|tx| {
            tx.execute("INSERT INTO kv(id, body) VALUES (?1, 'small')", (id,))
                .unwrap();
            Ok(())
        })
        .unwrap();
        id += 1;
        if step == 9 {
            assert_eq!(
                db.metrics_snapshot().passive_checkpoints,
                0,
                "first 10 writes within reusable WAL should not fire PASSIVE checkpoints"
            );
        }
    }
    let after_burst = db.metrics_snapshot();
    assert!(
        after_burst.passive_checkpoints <= 10,
        "reusable WAL thrashed PASSIVE checkpoints: {after_burst:?}"
    );
    assert!(
        after_burst.metadata_stat_calls < 260,
        "expected coalesced metadata stats, got {}",
        after_burst.metadata_stat_calls
    );

    // Pin WAL again and exceed the 256 KiB hard stop -> must reject with ResourceLimit.
    let pinner = db.try_pooled_read_connection().unwrap();
    pinner
        .execute_batch("BEGIN; SELECT COUNT(*) FROM kv;")
        .unwrap();
    let mut hit_hard_stop = false;
    for _ in 0..200 {
        let res = db.change::<_, AppError>(|tx| {
            tx.execute("INSERT INTO kv(id, body) VALUES (?1, ?2)", (id, &payload))
                .unwrap();
            Ok(())
        });
        id += 1;
        if matches!(res, Err(AppError::ResourceLimit(_))) {
            hit_hard_stop = true;
            break;
        }
        res.unwrap();
    }
    assert!(hit_hard_stop, "expected WAL hard stop above 256 KiB");
    assert!(db.metrics_snapshot().wal_hard_stops >= 1);

    // Release pinning reader -> next write truncates WAL and recovers cleanly.
    pinner.execute_batch("COMMIT;").unwrap();
    drop(pinner);
    db.change::<_, AppError>(|tx| {
        tx.execute("INSERT INTO kv(id, body) VALUES (?1, 'recovered')", (id,))
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(
        std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) <= 64 * 1024,
        "WAL should converge after recovery"
    );
}

#[test]
fn shutdown_checkpoint_drains_readers_truncates_all_sidecars_and_coalesces() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-db-shutdown-drain");
    let db = open_fixture_db(&dir, StorageLimits::production());

    // Dirty all four SQLite databases: sage.db, chat-search.db, provider-usage.db, artifacts.db.
    db.change::<_, AppError>(|tx| {
        tx.execute("INSERT INTO kv(id, body) VALUES (1, 'main')", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    db.chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "i1".into(),
            project_id: "p1".into(),
            chat_id: "c1".into(),
            session_id: "s1".into(),
            turn_id: "t1".into(),
            created_at: 10,
            ordinal: 1,
            content: "searchable shutdown check".into(),
        })
        .unwrap();
    db.provider_usage()
        .record_turn_spend(&TurnSpendInput {
            session_id: "s1".into(),
            runtime_epoch: 1,
            turn_id: "t1".into(),
            harness_id: "codex".into(),
            provider_hint: None,
            model_id: Some("gpt-5".into()),
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.01,
            recorded_at_ms: 1_000,
        })
        .unwrap();
    db.artifacts()
        .create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "doc".into(),
            title: "Doc".into(),
            kind: ArtifactKind::Markdown,
            language: None,
            content: "hello".into(),
            summary: "s".into(),
            actionable: false,
            now_ms: 1_000,
        })
        .unwrap();

    // Hold a pooled reader on another thread briefly while shutdown drains it.
    let db_reader = db.clone();
    let (tx_ready, rx_ready) = std::sync::mpsc::sync_channel(1);
    let handle = thread::spawn(move || {
        let reader = db_reader.try_pooled_read_connection().unwrap();
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0))
            .unwrap();
        tx_ready.send(()).unwrap();
        thread::sleep(Duration::from_millis(35));
        drop(reader);
    });
    rx_ready.recv().unwrap();
    assert_eq!(db.checked_out_read_connections(), 1);

    let report = db
        .checkpoint_and_close_within(Duration::from_secs(2))
        .unwrap();
    handle.join().unwrap();

    assert!(report.readers_drained);
    assert!(!report.main_wal_busy);
    assert!(!report.chat_search_wal_busy);
    assert!(!report.provider_usage_wal_busy);
    assert!(!report.artifacts_wal_busy);

    for sidecar in [
        "sage.db-wal",
        "chat-search.db-wal",
        "provider-usage.db-wal",
        "artifacts.db-wal",
    ] {
        let len = std::fs::metadata(dir.join(sidecar))
            .map(|m| m.len())
            .unwrap_or(0);
        assert_eq!(len, 0, "{sidecar} should be 0 bytes after clean shutdown");
    }

    // Second shutdown call with unchanged write_generation is coalesced (0 extra checkpoints).
    let truncates_before = db.metrics_snapshot().truncate_checkpoints;
    let second = db
        .checkpoint_and_close_within(Duration::from_secs(1))
        .unwrap();
    assert_eq!(second, report);
    assert_eq!(db.metrics_snapshot().truncate_checkpoints, truncates_before);
}
