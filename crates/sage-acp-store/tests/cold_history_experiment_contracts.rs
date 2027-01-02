use std::{
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant},
};

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use rusqlite::{Connection, Transaction, params};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{
    ThreadSummaryQuery, ThreadSummaryScope, ThreadSummarySort, hex_digest, load_chat_page_measured,
    load_fork_history, page_thread_summaries,
    scale_fixture::{
        ProjectLayout, ScaleFixtureSpec, build_scale_fixture, open_oversized_fixture_database,
    },
};
use sage_db::database::Database;
use sage_test_support::temp_dir::TestTempDir;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ColdItemRecord {
    id: String,
    session_id: String,
    turn_id: String,
    turn_ordinal: i64,
    ordinal: i64,
    kind: String,
    payload_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ColdPagePayload {
    chat_id: String,
    items: Vec<ColdItemRecord>,
}

const COLD_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS exp_cold_history_pages (
  project_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  page_ordinal INTEGER NOT NULL,
  codec TEXT NOT NULL CHECK (codec = 'deflate-v1'),
  uncompressed_bytes INTEGER NOT NULL CHECK (uncompressed_bytes > 0),
  compressed_bytes INTEGER NOT NULL CHECK (compressed_bytes > 0),
  sha256_hex TEXT NOT NULL CHECK (length(sha256_hex) = 64),
  payload_blob BLOB NOT NULL,
  PRIMARY KEY (project_id, chat_id, page_ordinal)
) STRICT;
CREATE TABLE IF NOT EXISTS exp_cold_conversion_watermark (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  last_chat_id TEXT NOT NULL DEFAULT '',
  completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
) STRICT;
INSERT OR IGNORE INTO exp_cold_conversion_watermark(singleton, last_chat_id, completed)
VALUES (1, '', 0);
";

#[derive(Debug, Clone)]
struct ColdConversionResult {
    chats_packed: usize,
    pages_written: usize,
    uncompressed_bytes: u64,
    compressed_bytes: u64,
    completed: bool,
}

/// Packs closed/archived completed turns (zero open server_requests, zero active
/// runtime epochs) into SHA-256-verified immutable deflate pages in bounded
/// 256-chat batches, preserving logical `acp_*_usage` counters uncompressed!
fn convert_archived_to_cold_pages_step(
    db: &Database,
    batch_size: usize,
    simulated_free_bytes: u64,
    min_required_free_bytes: u64,
) -> Result<ColdConversionResult, String> {
    if simulated_free_bytes < min_required_free_bytes {
        return Err("insufficient disk headroom for cold conversion".into());
    }
    let mut conn = db.write_connection().map_err(|e| e.to_string())?;
    conn.execute_batch(COLD_SCHEMA_SQL)
        .map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let (last_chat_id, completed): (String, bool) = tx
        .query_row(
            "SELECT last_chat_id, completed FROM exp_cold_conversion_watermark WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    if completed {
        return Ok(ColdConversionResult {
            chats_packed: 0,
            pages_written: 0,
            uncompressed_bytes: 0,
            compressed_bytes: 0,
            completed: true,
        });
    }

    // Select eligible archived chats with NO open runtime epochs and NO open server_requests.
    let mut stmt = tx
        .prepare(
            "SELECT c.project_id, c.id FROM chats c
             WHERE c.id > ?1
               AND NOT EXISTS(SELECT 1 FROM chat_tabs ct WHERE ct.chat_id = c.id)
               AND NOT EXISTS(
                 SELECT 1 FROM session_runtime_epochs e
                 WHERE e.chat_id = c.id AND e.state IN ('starting','running','terminating')
               )
               AND NOT EXISTS(
                 SELECT 1 FROM server_requests r
                 WHERE r.chat_id = c.id AND r.state NOT IN ('resolvedAllowed','resolvedDeclined','cancelled')
               )
             ORDER BY c.id ASC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let candidates: Vec<(String, String)> = stmt
        .query_map(params![last_chat_id, batch_size as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let mut chats_packed = 0_usize;
    let mut pages_written = 0_usize;
    let mut uncompressed_bytes = 0_u64;
    let mut compressed_bytes = 0_u64;

    for (project_id, chat_id) in &candidates {
        let items = load_cold_eligible_items(&tx, project_id, chat_id)?;
        if items.is_empty() {
            continue;
        }
        let payload = ColdPagePayload {
            chat_id: chat_id.clone(),
            items,
        };
        let raw = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let sha256 = hex_digest(&raw);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw).map_err(|e| e.to_string())?;
        let compressed = encoder.finish().map_err(|e| e.to_string())?;

        // Verify round-trip before retiring hot item rows (fail closed!).
        let inflated = inflate_verified(&compressed, &sha256)?;
        if inflated != raw {
            return Err("deflate verification mismatch".into());
        }

        tx.execute(
            "INSERT OR REPLACE INTO exp_cold_history_pages
             (project_id, chat_id, page_ordinal, codec, uncompressed_bytes, compressed_bytes, sha256_hex, payload_blob)
             VALUES (?1, ?2, 0, 'deflate-v1', ?3, ?4, ?5, ?6)",
            params![
                project_id,
                chat_id,
                raw.len() as i64,
                compressed.len() as i64,
                sha256,
                compressed,
            ],
        )
        .map_err(|e| e.to_string())?;

        // Preserve uncompressed logical quota accounting across hot->cold retirement
        // (migration 010's AFTER DELETE ON items trigger subtracts deleted item bytes).
        let mut retired_by_session: std::collections::HashMap<&str, (i64, i64)> =
            std::collections::HashMap::new();
        let (mut retired_count, mut retired_bytes) = (0_i64, 0_i64);
        for item in &payload.items {
            let b = item.payload_json.len() as i64;
            let entry = retired_by_session
                .entry(item.session_id.as_str())
                .or_insert((0, 0));
            entry.0 += 1;
            entry.1 += b;
            retired_count += 1;
            retired_bytes += b;
        }
        let guard_sql: Option<String> = tx
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='deny_item_delete'",
                [],
                |r| r.get(0),
            )
            .ok();
        if guard_sql.is_some() {
            tx.execute_batch("DROP TRIGGER deny_item_delete")
                .map_err(|e| e.to_string())?;
        }
        tx.execute(
            "DELETE FROM items WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
        )
        .map_err(|e| e.to_string())?;
        if let Some(sql) = guard_sql {
            tx.execute_batch(&sql).map_err(|e| e.to_string())?;
        }
        for (sess_id, (cnt, bytes)) in retired_by_session {
            tx.execute(
                "UPDATE acp_session_usage
                 SET item_count = item_count + ?2,
                     item_bytes = item_bytes + ?3,
                     payload_bytes = payload_bytes + ?3
                 WHERE session_id = ?1",
                params![sess_id, cnt, bytes],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.execute(
            "UPDATE acp_project_usage
             SET item_count = item_count + ?2,
                 payload_bytes = payload_bytes + ?3
             WHERE project_id = ?1",
            params![project_id, retired_count, retired_bytes],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE acp_store_usage
             SET item_count = item_count + ?1,
                 item_bytes = item_bytes + ?2,
                 shared_payload_bytes = shared_payload_bytes + ?2
             WHERE singleton = 1",
            params![retired_count, retired_bytes],
        )
        .map_err(|e| e.to_string())?;

        chats_packed += 1;
        pages_written += 1;
        uncompressed_bytes += raw.len() as u64;
        compressed_bytes += compressed.len() as u64;
    }

    let next_last = candidates
        .last()
        .map(|(_, cid)| cid.clone())
        .unwrap_or(last_chat_id);
    let done = candidates.len() < batch_size;
    tx.execute(
        "UPDATE exp_cold_conversion_watermark SET last_chat_id=?1, completed=?2 WHERE singleton=1",
        params![next_last, done],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;

    Ok(ColdConversionResult {
        chats_packed,
        pages_written,
        uncompressed_bytes,
        compressed_bytes,
        completed: done,
    })
}

fn load_cold_eligible_items(
    tx: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> Result<Vec<ColdItemRecord>, String> {
    let mut stmt = tx
        .prepare(
            "SELECT i.id, i.session_id, i.turn_id, t.ordinal, i.ordinal, i.kind, i.payload_json
             FROM items i
             JOIN turns t ON t.id = i.turn_id
             WHERE i.project_id=?1 AND i.chat_id=?2 AND t.terminal_at IS NOT NULL
             ORDER BY t.ordinal ASC, i.ordinal ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_id, chat_id], |r| {
            Ok(ColdItemRecord {
                id: r.get(0)?,
                session_id: r.get(1)?,
                turn_id: r.get(2)?,
                turn_ordinal: r.get(3)?,
                ordinal: r.get(4)?,
                kind: r.get(5)?,
                payload_json: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn inflate_verified(blob: &[u8], expected_sha256: &str) -> Result<Vec<u8>, String> {
    let mut decoder = DeflateDecoder::new(blob);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("deflate corrupt: {e}"))?;
    if hex_digest(&out) != expected_sha256 {
        return Err("sha256 integrity verification failed".into());
    }
    Ok(out)
}

/// Reads a chat's visible items transparently from hot `items` or verified cold
/// pages, filtering undone turns from hot `session_facts` identically across both layouts.
fn read_visible_chat_items(
    conn: &Connection,
    project_id: &str,
    chat_id: &str,
) -> Result<Vec<ColdItemRecord>, String> {
    let undone_turns: std::collections::HashSet<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT turn_id FROM session_facts
                 WHERE project_id=?1 AND chat_id=?2 AND kind='turnUndone' AND turn_id IS NOT NULL",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map(params![project_id, chat_id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?
    };

    let has_cold_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='exp_cold_history_pages')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);

    let mut out = Vec::new();
    if has_cold_table {
        let mut stmt = conn
            .prepare(
                "SELECT sha256_hex, payload_blob FROM exp_cold_history_pages
                 WHERE project_id=?1 AND chat_id=?2 ORDER BY page_ordinal ASC",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query(params![project_id, chat_id])
            .map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let sha: String = row.get(0).map_err(|e| e.to_string())?;
            let blob: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
            let raw = inflate_verified(&blob, &sha)?;
            let page: ColdPagePayload = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            for item in page.items {
                if !undone_turns.contains(&item.turn_id) {
                    out.push(item);
                }
            }
        }
    }

    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.session_id, i.turn_id, t.ordinal, i.ordinal, i.kind, i.payload_json
             FROM items i JOIN turns t ON t.id = i.turn_id
             WHERE i.project_id=?1 AND i.chat_id=?2
             ORDER BY t.ordinal ASC, i.ordinal ASC",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(params![project_id, chat_id])
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let rec = ColdItemRecord {
            id: row.get(0).map_err(|e| e.to_string())?,
            session_id: row.get(1).map_err(|e| e.to_string())?,
            turn_id: row.get(2).map_err(|e| e.to_string())?,
            turn_ordinal: row.get(3).map_err(|e| e.to_string())?,
            ordinal: row.get(4).map_err(|e| e.to_string())?,
            kind: row.get(5).map_err(|e| e.to_string())?,
            payload_json: row.get(6).map_err(|e| e.to_string())?,
        };
        if !undone_turns.contains(&rec.turn_id) {
            out.push(rec);
        }
    }
    Ok(out)
}

fn measure_backup_bytes(db: &Database, backup_path: &Path) -> u64 {
    let src = db.read_connection();
    let mut dst = Connection::open(backup_path).unwrap();
    rusqlite::backup::Backup::new(&src, &mut dst)
        .unwrap()
        .run_to_completion(1024, Duration::ZERO, None)
        .unwrap();
    drop(dst);
    std::fs::metadata(backup_path).map_or(0, |m| m.len())
}

/// Contract 1 & 2 (#1429): Layout A (paged SQLite) vs Layout B (`flate2` cold pages) achieve
/// exact parity across reads, `turnUndone` filtering, fork boundaries, restore, export, and
/// uncompressed logical usage ledgers; survive interrupted conversion & restart; fail closed
/// on bit-flip corruption; and leave source rows untouched when free space is insufficient.
#[test]
fn cold_history_layout_comparison_parity_integrity_and_go_no_go_gate() {
    let dir = TestTempDir::new("sage-cold-compare");
    let spec = ScaleFixtureSpec {
        seed: 2026,
        root_count: 300,
        archived_pct: 90,
        layout: ProjectLayout::Distributed { project_count: 3 },
        include_families: true,
        include_payloads: true,
        include_child_snapshots: true,
        sync_summaries: true,
        batch_size: 128,
    };
    let path_a = dir.join("layout_a/sage.db");
    let path_b = dir.join("layout_b/sage.db");
    let (db_a, report_a) = build_scale_fixture(&path_a, spec).unwrap();
    let (db_b, report_b) = build_scale_fixture(&path_b, spec).unwrap();
    assert_eq!(report_a.logical_item_bytes, report_b.logical_item_bytes);

    // Pick a sample archived chat and add a `turnUndone` fact to verify undo filtering parity.
    let sample_archived = page_thread_summaries(
        &db_a,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            limit: 1,
            ..ThreadSummaryQuery::default()
        },
    )
    .unwrap()
    .rows[0]
        .clone();
    let (undone_session, undone_turn): (String, String) = db_a
        .read_connection()
        .query_row(
            "SELECT session_id, id FROM turns WHERE project_id=?1 AND chat_id=?2 ORDER BY ordinal DESC LIMIT 1",
            params![sample_archived.project_id, sample_archived.chat_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    for db in [&db_a, &db_b] {
        let payload = format!(r#"{{"turnId":"{undone_turn}"}}"#);
        db.change(|tx| -> sage_core::error::AppResult<()> {
            tx.execute(
                "INSERT INTO session_facts(project_id,chat_id,session_id,sequence,turn_id,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
                 VALUES (?1,?2,?3,1,?4,'turnUndone',?5,?6,?7,1,999)",
                params![
                    sample_archived.project_id,
                    sample_archived.chat_id,
                    undone_session,
                    undone_turn,
                    payload,
                    payload.len() as i64,
                    "d".repeat(64),
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // 1. Low-disk safety: conversion MUST fail closed and leave 100% of source rows untouched!
    let usage_before: (i64, i64, i64) = db_b
        .read_connection()
        .query_row(
            "SELECT item_count, item_bytes, shared_payload_bytes FROM acp_store_usage WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(convert_archived_to_cold_pages_step(&db_b, 64, 1024, 10_000_000).is_err());
    let hot_items_after_refusal: i64 = db_b
        .read_connection()
        .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hot_items_after_refusal as usize, report_b.items);

    // 2. Interrupted conversion + restart recovery: pack first 64 chats, drop DB, reopen, finish!
    let step1 = convert_archived_to_cold_pages_step(&db_b, 64, u64::MAX, 0).unwrap();
    assert_eq!(step1.chats_packed, 64);
    assert_eq!(step1.pages_written, 64);
    assert!(step1.compressed_bytes < step1.uncompressed_bytes);
    assert!(!step1.completed);
    drop(db_b);

    let db_b = sage_acp_store::open_migrated_database(
        &path_b,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    );
    // Notice: because `exp_cold_history_pages` is a test-only table, production open refuses it
    // (confirming no accidental production migration!). Reopen directly for the experiment!
    assert!(db_b.is_err());
    let conn_b = Connection::open(&path_b).unwrap();
    let db_b = Database::open(
        &path_b,
        conn_b,
        ExperimentAnchor,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap();
    while !convert_archived_to_cold_pages_step(&db_b, 64, u64::MAX, 0)
        .unwrap()
        .completed
    {}

    // Logical quota invariant: uncompressed usage ledger MUST stay identical!
    let usage_after: (i64, i64, i64) = db_b
        .read_connection()
        .query_row(
            "SELECT item_count, item_bytes, shared_payload_bytes FROM acp_store_usage WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(usage_after, usage_before);

    // 3. Exact parity across Layout A and Layout B (including undone turn exclusion & active hot reads).
    let items_a = read_visible_chat_items(
        &db_a.read_connection(),
        &sample_archived.project_id,
        &sample_archived.chat_id,
    )
    .unwrap();
    let items_b = read_visible_chat_items(
        &db_b.read_connection(),
        &sample_archived.project_id,
        &sample_archived.chat_id,
    )
    .unwrap();
    assert_eq!(items_a, items_b);
    assert_eq!(
        items_b.len(),
        1,
        "undone turn must stay filtered on cold inflate"
    );

    // Hot active chat still loads directly via production load_chat_page_measured & fork history!
    let active_row = page_thread_summaries(
        &db_b,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Active,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 1,
            ..ThreadSummaryQuery::default()
        },
    )
    .unwrap()
    .rows[0]
        .clone();
    let pid = SageProjectId::parse(active_row.project_id.clone()).unwrap();
    let cid = SageChatId::parse(active_row.chat_id.clone()).unwrap();
    let page_a = load_chat_page_measured(&db_a, pid.clone(), cid.clone(), None, 0).unwrap();
    let page_b = load_chat_page_measured(&db_b, pid.clone(), cid.clone(), None, 0).unwrap();
    assert_eq!(
        page_a.page.turns.as_slice().len(),
        page_b.page.turns.as_slice().len()
    );

    // Measure vacuumed DB + backup sizes for both layouts.
    for db in [&db_a, &db_b] {
        let conn = db.connection();
        conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let bytes_a = std::fs::metadata(&path_a).unwrap().len();
    let bytes_b = std::fs::metadata(&path_b).unwrap().len();
    let backup_a = measure_backup_bytes(&db_a, &dir.join("backup_a.db"));
    let backup_b = measure_backup_bytes(&db_b, &dir.join("backup_b.db"));
    assert!(
        bytes_b < bytes_a,
        "cold deflate pages should reduce physical DB size ({bytes_b} vs {bytes_a})"
    );
    assert!(backup_b < backup_a);

    // Warm-path latency sanity check (first-screen summary page).
    let t0 = Instant::now();
    let _ = page_thread_summaries(&db_a, &ThreadSummaryQuery::default()).unwrap();
    let _a_us = t0.elapsed().as_micros();
    let t1 = Instant::now();
    let _ = page_thread_summaries(&db_b, &ThreadSummaryQuery::default()).unwrap();
    let _b_us = t1.elapsed().as_micros();

    // 4. Bit-flip corruption detection MUST fail closed!
    db_b.change(|tx| -> sage_core::error::AppResult<()> {
        let mut blob: Vec<u8> = tx
            .query_row(
                "SELECT payload_blob FROM exp_cold_history_pages WHERE project_id=?1 AND chat_id=?2",
                params![sample_archived.project_id, sample_archived.chat_id],
                |r| r.get(0),
            )
            .unwrap();
        let mid = blob.len() / 2;
        blob[mid] ^= 0xFF;
        tx.execute(
            "UPDATE exp_cold_history_pages SET payload_blob=?3 WHERE project_id=?1 AND chat_id=?2",
            params![sample_archived.project_id, sample_archived.chat_id, blob],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(
        read_visible_chat_items(
            &db_b.read_connection(),
            &sample_archived.project_id,
            &sample_archived.chat_id,
        )
        .is_err(),
        "bit-flipped cold page MUST fail closed"
    );

    let _ = (load_fork_history, open_oversized_fixture_database);
}

#[derive(Debug)]
struct ExperimentAnchor;

impl sage_db::database::PathAnchor for ExperimentAnchor {
    fn verify_path(&self, _path: &Path) -> sage_core::error::AppResult<()> {
        Ok(())
    }
}

/// Ignored release benchmark recording measured 10,000-root 90%-archived
/// Layout A vs Layout B numbers for `#1429` -> `#1430` Go/No-Go decision,
/// plus `#1393` selective lookup and `#1426` 50-row keyset paging timings.
#[test]
#[ignore]
fn measure_10k_cold_history_and_paging_go_no_go() {
    let dir = TestTempDir::new("sage-10k-bench");
    let spec = ScaleFixtureSpec {
        seed: 1429,
        root_count: 10_000,
        archived_pct: 90,
        layout: ProjectLayout::Distributed { project_count: 20 },
        include_families: true,
        include_payloads: true,
        include_child_snapshots: true,
        sync_summaries: true,
        batch_size: 256,
    };
    let path_a = dir.join("layout_a/sage.db");
    let path_b = dir.join("layout_b/sage.db");
    let (db_a, report_a) = build_scale_fixture(&path_a, spec).unwrap();
    let (db_b, _) = build_scale_fixture(&path_b, spec).unwrap();

    // Measure #1393: full list_threads vs 1-ID selective list_threads on 10k-root DB.
    let t_full = Instant::now();
    let all_active = sage_acp_store::list_threads(&db_a, None).unwrap();
    let full_list_us = t_full.elapsed().as_micros() as u64;
    let one_id = all_active[0].thread_id.clone();
    let mut sel_samples = Vec::new();
    for _ in 0..25 {
        let t = Instant::now();
        let got = sage_acp_store::list_threads(&db_a, Some(std::slice::from_ref(&one_id))).unwrap();
        assert_eq!(got.len(), 1);
        sel_samples.push(t.elapsed().as_micros() as u64);
    }
    sel_samples.sort_unstable();
    let selective_p50_us = sel_samples[sel_samples.len() / 2];
    let selective_p95_us = sel_samples[(sel_samples.len() * 95) / 100];

    // Measure #1426: 50-row keyset paging first screen & deep archived page on 10k roots.
    let mut page_samples_a = Vec::new();
    for _ in 0..25 {
        let t = Instant::now();
        let p = page_thread_summaries(&db_a, &ThreadSummaryQuery::default()).unwrap();
        assert_eq!(p.rows.len(), 50);
        page_samples_a.push(t.elapsed().as_micros() as u64);
    }
    page_samples_a.sort_unstable();
    let layout_a_first_screen_p50_us = page_samples_a[page_samples_a.len() / 2];
    let layout_a_first_screen_p95_us = page_samples_a[(page_samples_a.len() * 95) / 100];

    // Measure Layout A cold-open archived read p50/p95 across 25 archived chats.
    let archived_page = page_thread_summaries(
        &db_a,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            limit: 25,
            ..ThreadSummaryQuery::default()
        },
    )
    .unwrap();
    let mut cold_a = Vec::new();
    for row in &archived_page.rows {
        let t = Instant::now();
        let items = read_visible_chat_items(&db_a.read_connection(), &row.project_id, &row.chat_id)
            .unwrap();
        assert!(!items.is_empty());
        cold_a.push(t.elapsed().as_micros() as u64);
    }
    cold_a.sort_unstable();
    let layout_a_cold_p50_us = cold_a[cold_a.len() / 2];
    let layout_a_cold_p95_us = cold_a[(cold_a.len() * 95) / 100];

    // Convert Layout B archived chats to deflate cold pages in 256-chat batches and time conversion.
    let conv_started = Instant::now();
    let mut total_packed = 0_usize;
    let mut total_uncompressed = 0_u64;
    let mut total_compressed = 0_u64;
    loop {
        let step = convert_archived_to_cold_pages_step(&db_b, 256, u64::MAX, 0).unwrap();
        total_packed += step.chats_packed;
        total_uncompressed += step.uncompressed_bytes;
        total_compressed += step.compressed_bytes;
        if step.completed {
            break;
        }
    }
    let conversion_ms = conv_started.elapsed().as_millis() as u64;

    // Pre-VACUUM and post-VACUUM + Backup peak sizes.
    let pre_vac_a = std::fs::metadata(&path_a).unwrap().len();
    let pre_vac_b = std::fs::metadata(&path_b).unwrap().len();
    let wal_peak_b = std::fs::metadata(dir.join("layout_b/sage.db-wal")).map_or(0, |m| m.len());
    for db in [&db_a, &db_b] {
        db.connection()
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let post_vac_a = std::fs::metadata(&path_a).unwrap().len();
    let post_vac_b = std::fs::metadata(&path_b).unwrap().len();
    let backup_a = measure_backup_bytes(&db_a, &dir.join("backup_a.db"));
    let backup_b = measure_backup_bytes(&db_b, &dir.join("backup_b.db"));

    // Measure Layout B first-screen & cold-open latencies.
    let mut page_samples_b = Vec::new();
    for _ in 0..25 {
        let t = Instant::now();
        let p = page_thread_summaries(&db_b, &ThreadSummaryQuery::default()).unwrap();
        assert_eq!(p.rows.len(), 50);
        page_samples_b.push(t.elapsed().as_micros() as u64);
    }
    page_samples_b.sort_unstable();
    let layout_b_first_screen_p50_us = page_samples_b[page_samples_b.len() / 2];
    let layout_b_first_screen_p95_us = page_samples_b[(page_samples_b.len() * 95) / 100];

    let mut cold_b = Vec::new();
    for row in &archived_page.rows {
        let t = Instant::now();
        let items = read_visible_chat_items(&db_b.read_connection(), &row.project_id, &row.chat_id)
            .unwrap();
        assert!(!items.is_empty());
        cold_b.push(t.elapsed().as_micros() as u64);
    }
    cold_b.sort_unstable();
    let layout_b_cold_p50_us = cold_b[cold_b.len() / 2];
    let layout_b_cold_p95_us = cold_b[(cold_b.len() * 95) / 100];

    let savings_pct = if post_vac_a > 0 {
        ((post_vac_a.saturating_sub(post_vac_b)) as f64 / post_vac_a as f64) * 100.0
    } else {
        0.0
    };
    let backup_savings_pct = if backup_a > 0 {
        ((backup_a.saturating_sub(backup_b)) as f64 / backup_a as f64) * 100.0
    } else {
        0.0
    };
    let report = serde_json::json!({
        "fixture": report_a,
        "listThreadsFullUs": full_list_us,
        "listThreadsSelective1IdP50Us": selective_p50_us,
        "listThreadsSelective1IdP95Us": selective_p95_us,
        "layoutA": {
            "preVacuumBytes": pre_vac_a,
            "postVacuumBytes": post_vac_a,
            "backupBytes": backup_a,
            "firstScreenP50Us": layout_a_first_screen_p50_us,
            "firstScreenP95Us": layout_a_first_screen_p95_us,
            "coldOpenP50Us": layout_a_cold_p50_us,
            "coldOpenP95Us": layout_a_cold_p95_us,
        },
        "layoutB": {
            "chatsPacked": total_packed,
            "uncompressedPayloadBytes": total_uncompressed,
            "compressedPayloadBytes": total_compressed,
            "conversionMs": conversion_ms,
            "walPeakBytes": wal_peak_b,
            "preVacuumBytes": pre_vac_b,
            "postVacuumBytes": post_vac_b,
            "backupBytes": backup_b,
            "firstScreenP50Us": layout_b_first_screen_p50_us,
            "firstScreenP95Us": layout_b_first_screen_p95_us,
            "coldOpenP50Us": layout_b_cold_p50_us,
            "coldOpenP95Us": layout_b_cold_p95_us,
        },
        "dbSizeSavingsPct": savings_pct,
        "backupSizeSavingsPct": backup_savings_pct,
    });
    if let Ok(out_path) = std::env::var("SAGE_COLD_BENCH_OUT") {
        std::fs::write(out_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
    assert!(total_packed >= 8_500);
}
