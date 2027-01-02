//! Black-box contract tests for ChatSearchIndex WAL reader/writer separation,
//! equal-ms `(updated_at, rowid)` cursor pagination, bounded foreground tail, and move (#1427).
//!
//! Contracts locked in:
//! 1. Incremental catch-up with equal-millisecond edits indexes every row using the
//!    `(updated_at, rowid)` tuple cursor with 0 skips and performs 0 sync writes on
//!    unchanged repeated queries once complete.
//! 2. Bounded foreground tail reconciliation caps at `MAX_FOREGROUND_TAIL_ITEMS` without
//!    advancing the backlog watermark; concurrent disk WAL reads succeed alongside writes,
//!    cancellation halts queries cleanly, and `move_chat` isolates moved hits across projects.

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use sage_db::chat_search_index::{
    CatchUpBatch, ChatSearchIndex, ChatSearchWatermark, IndexedChatItem, MAX_FOREGROUND_TAIL_ITEMS,
    advance_equal_ms_cursor, equal_ms_cursor_includes,
};
use sage_test_support::temp_dir::TestTempDir;

fn item(
    rowid: i64,
    project: &str,
    chat: &str,
    updated_at: i64,
    text: &str,
) -> (i64, i64, IndexedChatItem) {
    (
        rowid,
        updated_at,
        IndexedChatItem {
            item_id: format!("item-{rowid}"),
            project_id: project.into(),
            chat_id: chat.into(),
            session_id: "s1".into(),
            turn_id: format!("t-{rowid}"),
            created_at: updated_at,
            ordinal: rowid,
            content: text.into(),
        },
    )
}

#[test]
fn equal_ms_cursor_catchup_indexes_all_tied_edits_and_skips_unchanged_repeat_writes() {
    let dir = TestTempDir::new("sage-fts-equal-ms");
    let index = ChatSearchIndex::open_for_database_path(&dir.join("sage.db")).unwrap();

    // 10 items sharing the exact same millisecond updated_at = 1000, plus 2 later edits.
    let mut source: Vec<(i64, i64, IndexedChatItem)> = (1..=10)
        .map(|rowid| {
            item(
                rowid,
                "p1",
                &format!("c-{rowid}"),
                1_000,
                &format!("tied_token_{rowid:02}"),
            )
        })
        .collect();
    source.push(item(11, "p1", "c-11", 1_001, "later_token_11"));
    source.push(item(12, "p1", "c-12", 1_001, "later_token_12"));

    let target_epoch = 42u64;
    let mut batches = 0usize;
    loop {
        let progress = index
            .run_incremental_catchup("p1", 3, target_epoch, |wm, limit| {
                let cursor = (wm.max_updated_at, wm.max_edited_rowid);
                let mut matching: Vec<_> = source
                    .iter()
                    .filter(|(rowid, updated_at, _)| {
                        equal_ms_cursor_includes(*updated_at, *rowid, cursor)
                    })
                    .collect();
                matching.sort_by_key(|(rowid, updated_at, _)| (*updated_at, *rowid));
                let has_more = matching.len() > limit;
                let take = &matching[..matching.len().min(limit)];
                let mut next = wm;
                let mut cur = cursor;
                for (rowid, updated_at, _) in take {
                    next.max_rowid = next.max_rowid.max(*rowid);
                    cur = advance_equal_ms_cursor(cur, (*updated_at, *rowid));
                }
                next.max_updated_at = cur.0;
                next.max_edited_rowid = cur.1;
                Ok(CatchUpBatch {
                    entries: take.iter().map(|(_, _, entry)| entry.clone()).collect(),
                    next_watermark: next,
                    has_more,
                })
            })
            .unwrap();
        batches += 1;
        if progress.complete {
            break;
        }
    }
    assert_eq!(batches, 4);

    // Every single equal-ms tied item and later item must be searchable.
    for rowid in 1..=10 {
        let hits = index
            .query("p1", &format!("tied_token_{rowid:02}"), 10)
            .unwrap();
        assert_eq!(hits.len(), 1, "missing tied equal-ms rowid {rowid}");
    }
    assert_eq!(index.query("p1", "later_token_12", 10).unwrap().len(), 1);

    // Unchanged repeated catch-up at same epoch must execute ZERO writes.
    let writes_before = index.write_count();
    let repeat = index
        .run_incremental_catchup("p1", 3, target_epoch, |_, _| {
            panic!("fetch_batch must not run when already up to date");
        })
        .unwrap();
    assert!(repeat.complete);
    assert_eq!(repeat.writes, 0);
    assert_eq!(index.write_count(), writes_before);

    // Advancing target_epoch re-enables catch-up for a newly arriving edit in the same ms (1001).
    source.push(item(13, "p1", "c-13", 1_001, "same_ms_late_edit"));
    let progress = index
        .run_incremental_catchup("p1", 10, target_epoch + 1, |wm, _| {
            let cursor = (wm.max_updated_at, wm.max_edited_rowid);
            let matching: Vec<_> = source
                .iter()
                .filter(|(rowid, updated_at, _)| {
                    equal_ms_cursor_includes(*updated_at, *rowid, cursor)
                })
                .collect();
            assert_eq!(matching.len(), 1);
            let (rowid, updated_at, entry) = matching[0];
            Ok(CatchUpBatch {
                entries: vec![entry.clone()],
                next_watermark: ChatSearchWatermark {
                    max_rowid: wm.max_rowid.max(*rowid),
                    max_updated_at: *updated_at,
                    max_edited_rowid: *rowid,
                    complete: true,
                    indexed_epoch: target_epoch + 1,
                },
                has_more: false,
            })
        })
        .unwrap();
    assert!(progress.complete);
    assert_eq!(index.query("p1", "same_ms_late_edit", 10).unwrap().len(), 1);
}

#[test]
fn bounded_tail_concurrent_wal_reader_cancel_and_move_chat_work_cleanly() {
    let dir = TestTempDir::new("sage-fts-concurrent");
    let index = Arc::new(ChatSearchIndex::open_for_database_path(&dir.join("sage.db")).unwrap());

    // Bounded foreground tail caps at MAX_FOREGROUND_TAIL_ITEMS and leaves watermark incomplete.
    let tail_entries: Vec<IndexedChatItem> = (0..100)
        .map(|i| item(i, "p1", "fresh-chat", 2_000 + i, &format!("fresh_msg_{i}")).2)
        .collect();
    let applied = index.upsert_recent_tail("p1", &tail_entries, 100).unwrap();
    assert_eq!(applied, MAX_FOREGROUND_TAIL_ITEMS);
    assert!(!index.watermark_state("p1").unwrap().complete);
    assert_eq!(index.query("p1", "fresh_msg_0", 5).unwrap().len(), 1);
    assert!(index.query("p1", "fresh_msg_99", 5).unwrap().is_empty());

    // Concurrent WAL reader and writer on disk DB do not fail or stall.
    let barrier = Arc::new(Barrier::new(2));
    let writer_idx = Arc::clone(&index);
    let writer_barrier = Arc::clone(&barrier);
    let writer = thread::spawn(move || {
        writer_barrier.wait();
        for batch in 0..10i64 {
            let entries: Vec<_> = (0..20)
                .map(|j| {
                    let id = 1_000 + batch * 20 + j;
                    item(id, "p1", "stream-chat", 3_000 + id, "concurrent_wal_probe").2
                })
                .collect();
            writer_idx.upsert_items_batch(&entries).unwrap();
        }
    });
    barrier.wait();
    for _ in 0..20 {
        let hits = index.query("p1", "fresh_msg_0", 5).unwrap();
        assert_eq!(hits.len(), 1);
    }
    writer.join().unwrap();
    assert!(
        !index
            .query("p1", "concurrent_wal_probe", 5)
            .unwrap()
            .is_empty()
    );

    // Pre-cancelled query returns empty cleanly.
    let cancel = Arc::new(AtomicBool::new(true));
    assert!(
        index
            .query_cancellable("p1", "fresh_msg_0", 5, Some(&cancel))
            .unwrap()
            .is_empty()
    );
    cancel.store(false, Ordering::Release);
    assert_eq!(
        index
            .query_cancellable("p1", "fresh_msg_0", 5, Some(&cancel))
            .unwrap()
            .len(),
        1
    );

    // Moving a chat migrates its searchable hits cleanly from p1 to p2.
    let moved = index.move_chat("p1", "p2", "fresh-chat").unwrap();
    assert_eq!(moved, MAX_FOREGROUND_TAIL_ITEMS);
    assert!(index.query("p1", "fresh_msg_0", 5).unwrap().is_empty());
    assert_eq!(index.query("p2", "fresh_msg_0", 5).unwrap().len(), 1);

    assert!(index.checkpoint_and_close_checked());
    let wal_len = std::fs::metadata(dir.join("chat-search.db-wal"))
        .map(|m| m.len())
        .unwrap_or(0);
    assert_eq!(wal_len, 0);
}

#[test]
fn literal_unicode_and_quoted_queries_match_until_chat_is_deleted() {
    let mut entries: Vec<_> = (0..5_000)
        .map(|ordinal| item(ordinal, "p1", "routine", ordinal, "a routine reply").2)
        .collect();
    let needle = "contains 100%_literal Ω and \"quoted\" text";
    entries.push(item(5_000, "p1", "special", 5_000, needle).2);
    let index = ChatSearchIndex::open_for_database_path(std::path::Path::new(":memory:")).unwrap();
    index.upsert_batch("p1", 5_001, 9_999, &entries).unwrap();

    for query in ["%_literal Ω", "\"quoted\"", "Ω"] {
        let hits = index.query("p1", query, 64).unwrap();
        assert_eq!(hits.len(), 1, "{query}");
        assert_eq!(hits[0].chat_id, "special", "{query}");
    }
    assert_eq!(index.delete_chat("p1", "special").unwrap(), 1);
    for query in ["%_literal Ω", "\"quoted\"", "Ω"] {
        assert!(index.query("p1", query, 64).unwrap().is_empty(), "{query}");
    }
    let newest = index.query("p1", "routine reply", 3).unwrap();
    let newest: Vec<_> = newest.iter().map(|hit| hit.turn_id.as_str()).collect();
    assert_eq!(newest, ["t-4999", "t-4998", "t-4997"]);
}
