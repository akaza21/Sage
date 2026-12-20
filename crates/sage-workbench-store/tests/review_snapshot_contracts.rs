//! `"Changes since your last review"` SQLite checkpoint contracts (`PR-10b`):
//! 1. Lazy schema, idempotent `mark_chat_reviewed` touching `marked_at_ms` for LRU eviction (`R6`),
//!    file/excerpt/binary bounds, and `VACUUM INTO` backup + reopen.
//! 2. Honest `Agent` / `User` / `Mixed` / `Unknown` authorship invariant to newest-first turn order (`R8`).

use sage_domain::resource::ResourceRef;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    ChangeAuthorship as Auth, CurrentReviewFileState as Cur, MAX_REVIEW_CHECKPOINTS as MAX_CP,
    MAX_REVIEW_SNAPSHOT_FILE_BYTES as MAX_B, MAX_REVIEW_SNAPSHOT_FILES as MAX_F,
    ReviewSnapshotFileInput as SnapIn, SettingsStore, TurnFileEditPair as Pair,
    compute_changes_since_last_review, content_sha256_hex as sha,
};

fn r(p: &str) -> ResourceRef {
    ResourceRef {
        root_id: "r1".into(),
        relative_path: p.into(),
    }
}

fn snap(p: &str, h: Option<&str>, ex: &str) -> SnapIn {
    SnapIn {
        resource: r(p),
        content_sha256: h.map(str::to_owned),
        excerpt: Some(ex.into()),
        deleted: false,
    }
}

#[test]
fn review_snapshot_persistence_bounds_lru_backup_and_authorship_contract() {
    let dir = TestTempDir::new("sage-review-snap");
    let store = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
    // Lazy table creation: unopened/unused store returns None without mutating DB.
    assert!(store.load_review_checkpoint("p1", "c1").unwrap().is_none());

    let (h0, h1, h2, hu) = (sha(b"v0"), sha(b"v1"), sha(b"v2"), sha(b"user"));
    let big = "x".repeat(MAX_B + 128);
    let mut inputs: Vec<SnapIn> = (0..(MAX_F + 4))
        .map(|i| {
            snap(
                &format!("src/f{i:03}.rs"),
                Some(&h1),
                if i == 0 {
                    &big
                } else if i == 1 {
                    "bin\0data"
                } else {
                    "ok"
                },
            )
        })
        .collect();
    inputs.push(snap("src/f002.rs", Some(&h1), "deduped"));

    let first = store
        .mark_chat_reviewed("p1", "c1", Some("t1"), 1_000, &inputs)
        .unwrap();
    let f = &first.checkpoint.files;
    assert!(
        first.changed && first.checkpoint.files_truncated && first.checkpoint.checkpoint_seq == 1
    );
    assert!(f.len() == MAX_F && f[0].excerpt.as_deref().map(str::len) == Some(MAX_B));
    assert!(
        f[0].excerpt_truncated
            && f[1].excerpt.is_none()
            && f[2].excerpt.as_deref() == Some("deduped")
    );

    // R6: Idempotent re-mark keeps seq=1 and touches marked_at_ms so c1 survives eviction ahead of stale c2.
    let small = [snap("a.rs", Some(&h0), "ok")];
    store
        .mark_chat_reviewed("p1", "c2", Some("t1"), 1_500, &small)
        .unwrap();
    let rep = store
        .mark_chat_reviewed("p1", "c1", Some("t1"), 2_000, &inputs)
        .unwrap();
    assert!(
        !rep.changed && rep.checkpoint.checkpoint_seq == 1 && rep.checkpoint.marked_at_ms == 2_000
    );

    let bak = dir.path().join("settings.bak.db");
    store.backup_database_to(&bak).unwrap();
    let re = SettingsStore::open(&bak).unwrap();
    assert_eq!(
        re.load_review_checkpoint("p1", "c1").unwrap(),
        Some(rep.checkpoint)
    );
    for i in 0..(MAX_CP - 1) {
        re.mark_chat_reviewed("p1", &format!("f-{i}"), None, 3_000 + i as i64, &small)
            .unwrap();
    }
    assert!(
        re.load_review_checkpoint("p1", "c2").unwrap().is_none()
            && re.load_review_checkpoint("p1", "c1").unwrap().is_some()
    );
    assert!(
        re.clear_review_checkpoint("p1", "c1").unwrap()
            && re.load_review_checkpoint("p1", "c1").unwrap().is_none()
    );

    // R8: Pass t3 (ordinal 3) BEFORE t2 (ordinal 2) (Sage newest-first order) and verify Agent chain.
    let cp_files = [
        ("same.rs", Some(&*h0)),
        ("agent.rs", Some(&*h0)),
        ("user.rs", Some(&*h0)),
        ("mixed.rs", Some(&*h0)),
        ("unknown.rs", None),
    ]
    .map(|(p, h)| snap(p, h, "b"));
    let cp = store
        .mark_chat_reviewed("p1", "c3", Some("t1"), 100, &cp_files)
        .unwrap()
        .checkpoint;
    let cur = |(p, h): (&str, &str)| Cur {
        resource: r(p),
        exists: true,
        content_sha256: Some(h.into()),
    };
    let pair = |(p, t, ord, b, a): (&str, &str, u64, Option<&str>, &str)| Pair {
        resource: r(p),
        turn_id: t.into(),
        turn_ordinal: ord,
        before_sha256: b.map(str::to_owned),
        after_sha256: Some(a.into()),
    };
    let current = [
        ("same.rs", &*h0),
        ("agent.rs", &*h2),
        ("user.rs", &*hu),
        ("mixed.rs", &*hu),
        ("unknown.rs", &*h1),
    ]
    .map(cur);
    let pairs = [
        ("agent.rs", "t3", 3, Some(&*h1), &*h2),
        ("agent.rs", "t2", 2, Some(&*h0), &*h1),
        ("mixed.rs", "t2", 2, Some(&*h0), &*h1),
        ("unknown.rs", "t2", 2, None, &*h1),
    ]
    .map(pair);
    let diff = compute_changes_since_last_review(Some(&cp), &current, &pairs);
    let got: Vec<_> = diff
        .iter()
        .map(|d| (d.resource.relative_path.as_str(), d.authorship))
        .collect();
    assert_eq!(
        got,
        [
            ("agent.rs", Auth::Agent),
            ("user.rs", Auth::User),
            ("mixed.rs", Auth::Mixed),
            ("unknown.rs", Auth::Unknown)
        ]
    );
    assert_eq!(diff[0].agent_turn_ids, ["t2", "t3"]);
}
