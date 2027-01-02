//! Black-box contract tests for ArtifactStore performance & storage guarantees:
//! #1386 (metadata-only overview/search), #1387 (cursor-preserving discovery),
//! #1389 (collision-safe payload dedup & verified mirror skip), #1419 (single-range blob read),
//! and #1431 (shared-blob deduplicated reclaimable preview & orphan reconciliation).
//!
//! Contracts locked in:
//! 1. Metadata-only overview/count/digest/cursor queries serve 128 x 64 KiB artifacts with
//!    exact annotation totals, strict keyset cursor preservation across boundary counts and
//!    tied timestamps, and chat-scoped content-prefix search.
//! 2. Identical version payloads deduplicate collision-safely into `artifact_payloads`, skip
//!    redundant on-disk mirror syncs while repairing missing/corrupted mirrors, and refuse
//!    unknown future schema versions.
//! 3. Single-range media blob reads validate bounds and return `version_tag`; reclaimable
//!    previews never mutate or double-count shared blobs/payloads, and `reconcile_orphans`
//!    cleans crash leftovers idempotently.

use std::fs;

use rusqlite::Connection;
use sage_core::artifacts::{
    ArtifactKind, CreateAnnotationInput, CreateArtifactInput, UpdateArtifactInput,
};
use sage_core::error::AppError;
use sage_db::artifacts::ArtifactStore;
use sage_test_support::temp_dir::TestTempDir;

const PNG_1X1_ALPHA: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const GIF_2X2: &[u8] = b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x02\x44\x01\x00\x3b";

fn mk_input(
    chat: &str,
    id: &str,
    title: &str,
    content: String,
    now_ms: i64,
) -> CreateArtifactInput {
    CreateArtifactInput {
        project_id: "p1".into(),
        chat_id: chat.into(),
        turn_id: None,
        id: id.into(),
        title: title.into(),
        kind: ArtifactKind::Markdown,
        language: None,
        content,
        summary: format!("summary-{id}"),
        actionable: false,
        now_ms,
    }
}

#[test]
fn metadata_overview_digests_search_and_cursor_discovery_handle_128_large_artifacts() {
    let dir = TestTempDir::new("sage-art-overview-cursor");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let big_body = "M".repeat(64 * 1024);

    // Seed 128 artifacts with intentional tied timestamps every 4 items.
    for i in 0..128usize {
        let body = if i == 100 {
            format!("unique_body_needle_100\n{big_body}")
        } else {
            big_body.clone()
        };
        let ts = 1_000 + (i / 4) as i64;
        store
            .create_artifact(&mk_input(
                "c1",
                &format!("art-{i:03}"),
                &format!("Doc {i}"),
                body,
                ts,
            ))
            .unwrap();
    }
    store
        .create_artifact(&mk_input(
            "c2",
            "other-chat",
            "Other",
            "unique_body_needle_100".into(),
            9_999,
        ))
        .unwrap();

    // Add unresolved annotation on an older artifact (not in top-5) and a resolved one on newest.
    for (ann_id, art_id, resolved) in [("a1", "art-000", false), ("a2", "art-127", true)] {
        store
            .create_annotation(&CreateAnnotationInput {
                id: ann_id.into(),
                project_id: "p1".into(),
                chat_id: "c1".into(),
                artifact_id: art_id.into(),
                version: Some(1),
                quote: "q".into(),
                anchor: "a".into(),
                anchor_kind: None,
                anchor_json: None,
                comment: "note".into(),
                now_ms: 2_000,
            })
            .unwrap();
        if resolved {
            store
                .set_annotation_resolved("p1", "c1", art_id, ann_id, true, 2_001)
                .unwrap();
        }
    }

    assert_eq!(store.count_artifacts("p1", "c1").unwrap(), 128);
    let overview = store.chat_artifact_overview("p1", "c1", 5).unwrap();
    assert_eq!(overview.total_count, 128);
    assert_eq!(overview.unresolved_annotation_total, 1);
    assert_eq!(overview.resolved_annotation_total, 1);
    assert_eq!(overview.top_items.len(), 5);
    assert!(overview.top_items[0].file_path.is_some());

    let digests = store.list_artifact_content_digests("p1", "c1").unwrap();
    assert_eq!(digests.len(), 128);
    assert_eq!(digests["art-000"], digests["art-001"]);
    assert_ne!(digests["art-000"], digests["art-100"]);

    // Chat-scoped search finds body prefix match only inside c1, never leaking c2.
    let hits = store
        .search_chat_artifact_ids("p1", "c1", "unique_body_needle_100", 10)
        .unwrap();
    assert_eq!(hits, vec!["art-100"]);

    // Keyset pagination preserves continuation cursor across boundary sizes (32, 33, 5) with 0 gaps/dupes.
    for page_size in [5usize, 32, 33, 128] {
        let mut cursor = None;
        let mut collected = Vec::new();
        loop {
            let page = store
                .list_artifacts_page("p1", "c1", cursor.as_ref(), page_size)
                .unwrap();
            assert_eq!(page.has_more, page.next_cursor.is_some());
            collected.extend(page.items.into_iter().map(|a| a.id));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(collected.len(), 128, "page_size={page_size}");
        let unique: std::collections::HashSet<_> = collected.iter().collect();
        assert_eq!(unique.len(), 128, "duplicate id at page_size={page_size}");
    }
}

#[test]
fn payload_dedup_collision_safety_mirror_skip_and_schema_guard() {
    let dir = TestTempDir::new("sage-art-dedup");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let repeated = "R".repeat(64 * 1024);

    store
        .create_artifact(&mk_input("c1", "spec", "Spec v1", repeated.clone(), 100))
        .unwrap();
    assert_eq!(store.mirror_write_stats().writes, 1);

    // 199 updates: 90% repeat identical 64 KiB payload, 10% distinct payloads.
    for v in 2..=200i64 {
        let body = if v % 10 == 0 {
            format!("distinct-v{v}\n{repeated}")
        } else {
            repeated.clone()
        };
        store
            .update_artifact(&UpdateArtifactInput {
                project_id: "p1".into(),
                chat_id: "c1".into(),
                turn_id: None,
                id: "spec".into(),
                content: body,
                summary: Some(format!("rev {v}")),
                title: Some(format!("Spec v{v}")),
                now_ms: 100 + v,
            })
            .unwrap();
    }

    // Verify deduplication in SQLite: <= 21 unique payloads stored, 0 inline content duplication.
    let conn = Connection::open(dir.join("artifacts.db")).unwrap();
    let payload_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM artifact_payloads", [], |r| r.get(0))
        .unwrap();
    let inline_bytes: i64 = conn
        .query_row(
            "SELECT SUM(LENGTH(content)) FROM artifact_versions",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(payload_rows, 21);
    assert_eq!(inline_bytes, 0);

    // Identical consecutive saves skipped on-disk mirror rewrites.
    let stats = store.mirror_write_stats();
    assert!(
        stats.skips >= 150,
        "expected mirror write skips, got {stats:?}"
    );

    // Read back both duplicate and distinct versions accurately.
    let v1 = store.read_artifact("p1", "c1", "spec", Some(1)).unwrap();
    let v20 = store.read_artifact("p1", "c1", "spec", Some(20)).unwrap();
    let v200 = store.read_artifact("p1", "c1", "spec", Some(200)).unwrap();
    assert_eq!(v1.content, repeated);
    assert!(v20.content.starts_with("distinct-v20\n"));
    assert!(v200.content.starts_with("distinct-v200\n"));

    // Mirror repair: corrupting or deleting the mirror triggers repair on next identical save.
    let mirror_path = dir.join("artifacts").join("p1").join("c1").join("spec2.md");
    store
        .create_artifact(&mk_input("c1", "spec2", "S2", "exact-bytes".into(), 500))
        .unwrap();
    let writes_before = store.mirror_write_stats().writes;
    let skips_before = store.mirror_write_stats().skips;
    store
        .update_artifact(&UpdateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "spec2".into(),
            content: "exact-bytes".into(),
            summary: None,
            title: None,
            now_ms: 501,
        })
        .unwrap();
    assert_eq!(store.mirror_write_stats().writes, writes_before);
    assert_eq!(store.mirror_write_stats().skips, skips_before + 1);

    fs::write(&mirror_path, "corrupted!!").unwrap();
    store
        .update_artifact(&UpdateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "spec2".into(),
            content: "exact-bytes".into(),
            summary: None,
            title: None,
            now_ms: 502,
        })
        .unwrap();
    assert_eq!(store.mirror_write_stats().writes, writes_before + 1);
    assert_eq!(fs::read_to_string(&mirror_path).unwrap(), "exact-bytes");

    // Collision safety: seed a fake row with the exact sha256 + byte_len of "body-B" but content "body-A".
    let body_b = "body-B";
    let body_a = "body-A";
    let sha_b = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(body_b.as_bytes()))
    };
    conn.execute(
        "INSERT INTO artifact_payloads(sha256, byte_len, content) VALUES (?1, ?2, ?3)",
        (&sha_b, body_b.len() as i64, body_a),
    )
    .unwrap();
    store
        .create_artifact(&mk_input("c1", "coll", "Coll", body_b.into(), 600))
        .unwrap();
    let loaded = store.read_artifact("p1", "c1", "coll", None).unwrap();
    assert_eq!(loaded.content, body_b);

    // Future schema version refusal.
    drop(store);
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    assert!(matches!(
        ArtifactStore::open_in_directory(&dir),
        Err(AppError::Unsupported(_))
    ));
}

#[test]
fn single_range_blob_read_reclaimable_preview_and_orphan_reconciliation() {
    let dir = TestTempDir::new("sage-art-range-cleanup");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();

    let png = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    let gif = store.store_media_blob(GIF_2X2, Some("gif")).unwrap();
    let png_sha = png.sha256.as_deref().unwrap();
    let png_json = png.to_json_string().unwrap();
    let gif_json = gif.to_json_string().unwrap();

    // Range read contract (#1419): exact slice + version_tag + EOF boundary + malformed range rejection.
    let slice = store.read_media_blob_range(png_sha, "png", 8, 16).unwrap();
    assert_eq!(slice.bytes, &PNG_1X1_ALPHA[8..24]);
    assert_eq!(slice.offset, 8);
    assert_eq!(slice.total_bytes, PNG_1X1_ALPHA.len() as u64);
    assert_eq!(slice.version_tag, png_sha);
    assert!(!slice.eof);

    let at_end = store
        .read_media_blob_range(png_sha, "png", PNG_1X1_ALPHA.len() as u64, 16)
        .unwrap();
    assert!(at_end.bytes.is_empty() && at_end.eof);

    assert!(matches!(
        store.read_media_blob_range(png_sha, "png", 0, 0),
        Err(AppError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.read_media_blob_range(png_sha, "png", PNG_1X1_ALPHA.len() as u64 + 1, 16),
        Err(AppError::InvalidRequest(_))
    ));

    // Shared PNG + shared text payload across c1 and c2; unique GIF + unique text only in c1.
    store
        .create_artifact(&CreateArtifactInput {
            kind: ArtifactKind::Image,
            ..mk_input("c1", "shared-img", "Shared", png_json.clone(), 10)
        })
        .unwrap();
    store
        .create_artifact(&CreateArtifactInput {
            kind: ArtifactKind::Image,
            ..mk_input("c2", "shared-img", "Shared", png_json.clone(), 11)
        })
        .unwrap();
    store
        .create_artifact(&CreateArtifactInput {
            kind: ArtifactKind::Image,
            ..mk_input("c1", "unique-gif", "Unique", gif_json.clone(), 12)
        })
        .unwrap();
    store
        .create_artifact(&mk_input(
            "c1",
            "shared-doc",
            "SharedDoc",
            "shared-text-12345".into(),
            13,
        ))
        .unwrap();
    store
        .create_artifact(&mk_input(
            "c2",
            "shared-doc",
            "SharedDoc",
            "shared-text-12345".into(),
            14,
        ))
        .unwrap();
    store
        .create_artifact(&mk_input(
            "c1",
            "only-c1",
            "OnlyC1",
            "unique-c1-payload".into(),
            15,
        ))
        .unwrap();

    // Preview c1 alone: shared PNG and shared text payload must NOT be counted as reclaimable.
    let preview_c1 = store
        .preview_reclaimable_for_chats(&[("p1", "c1")])
        .unwrap();
    assert_eq!(preview_c1.artifact_count, 4);
    assert_eq!(preview_c1.reclaimable_blob_count, 1);
    assert_eq!(preview_c1.reclaimable_blob_bytes, GIF_2X2.len() as u64);
    assert_eq!(preview_c1.shared_retained_blob_count, 1);
    assert_eq!(
        preview_c1.reclaimable_payload_bytes,
        (gif_json.len() + "unique-c1-payload".len()) as u64
    );
    assert!(preview_c1.reclaimable_mirror_bytes > 0);

    // Preview c1 + c2 together: shared PNG and shared payload counted ONCE (zero double-counting!).
    let preview_both = store
        .preview_reclaimable_for_chats(&[("p1", "c1"), ("p1", "c2"), ("p1", "c1")])
        .unwrap();
    assert_eq!(preview_both.reclaimable_blob_count, 2);
    assert_eq!(preview_both.shared_retained_blob_count, 0);
    assert_eq!(
        preview_both.reclaimable_blob_bytes,
        (PNG_1X1_ALPHA.len() + GIF_2X2.len()) as u64
    );
    assert_eq!(
        preview_both.reclaimable_payload_bytes,
        (png_json.len() + gif_json.len() + "shared-text-12345".len() + "unique-c1-payload".len())
            as u64
    );

    // Preview performed zero mutations.
    assert_eq!(store.count_artifacts("p1", "c1").unwrap(), 4);

    // Purge c1 retains shared PNG for c2 and drops unique GIF.
    assert_eq!(store.purge_chats(&[("p1", "c1")]).unwrap(), 4);
    assert!(store.read_media_blob_range(png_sha, "png", 0, 16).is_ok());
    assert!(
        store
            .read_media_blob_range(gif.sha256.as_deref().unwrap(), "gif", 0, 16)
            .is_err()
    );

    // Simulate crash orphans (unreferenced blob + stale mirror dir + dead chat c2) and reconcile.
    let orphan_blob = dir
        .join("artifacts")
        .join("blobs")
        .join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png");
    fs::write(&orphan_blob, PNG_1X1_ALPHA).unwrap();
    let orphan_mirror = dir.join("artifacts").join("p1").join("ghost-chat");
    fs::create_dir_all(&orphan_mirror).unwrap();
    fs::write(orphan_mirror.join("old.md"), "ghost").unwrap();

    let first = store.reconcile_orphans(|_, _| false).unwrap();
    assert_eq!(first.purged_chats, 1);
    assert_eq!(first.purged_artifacts, 2);
    assert_eq!(first.removed_orphan_blobs, 1);
    assert_eq!(first.removed_orphan_mirror_dirs, 1);
    assert!(!orphan_blob.exists());
    assert!(!orphan_mirror.exists());

    // Second reconciliation is idempotent (all zeroes).
    let second = store.reconcile_orphans(|_, _| false).unwrap();
    assert_eq!(second, Default::default());
}
