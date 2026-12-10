use super::*;

fn temp_spill_root(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("sage-spill-{label}-{}", uuid::Uuid::new_v4()))
}

#[test]
fn write_and_read_slices_preserve_utf8_boundaries_to_eof() {
    let root = temp_spill_root("utf8");
    let store = OutputSpillStore::new(root.clone());
    let payload = "alpha 🚀 beta\ngamma 日本語 delta\n".repeat(4);
    let spill = store
        .write_redacted("sess-1", payload.as_bytes())
        .expect("write");
    assert_eq!(spill.total_bytes, payload.len() as u64);
    assert_eq!(spill.lines, 8);
    assert!(is_hex64(spill.digest.as_str()));

    let mut reconstructed = String::new();
    let mut cursor = 0u64;
    loop {
        // Choose a small odd slice size that cuts inside multi-byte UTF-8 sequences.
        let chunk = store
            .read_slice("sess-1", spill.digest.as_str(), cursor, 11)
            .expect("slice");
        assert_eq!(chunk.start, cursor);
        assert_eq!(chunk.size, payload.len() as u64);
        reconstructed.push_str(&chunk.text);
        if chunk.next == chunk.size {
            break;
        }
        assert!(chunk.next > cursor);
        cursor = chunk.next;
    }
    assert_eq!(reconstructed, payload);
    store.sweep_stale();
    assert!(!root.exists());
}

#[test]
fn lru_eviction_enforces_slot_session_and_global_caps_and_deletes_files() {
    let root = temp_spill_root("lru");
    let store = OutputSpillStore::with_limits(
        root.clone(),
        SpillLimits {
            max_blob_bytes: 32,
            max_session_bytes: 40,
            max_global_bytes: 60,
            max_slots: 3,
        },
    );

    // Blob truncation at max_blob_bytes.
    let big = "a".repeat(100);
    let truncated = store.write_redacted("sess-a", big.as_bytes()).unwrap();
    assert_eq!(truncated.total_bytes, 32);

    // Writing a second 20-byte blob into sess-a exceeds max_session_bytes (40) -> evicts `truncated`.
    let second = store
        .write_redacted("sess-a", b"01234567890123456789")
        .unwrap();
    assert_eq!(
        store.read_slice("sess-a", truncated.digest.as_str(), 0, 64),
        Err(SpillReadError::Unavailable)
    );
    assert!(
        !root
            .join("sess-a")
            .join(format!("{}.bin", truncated.digest.as_str()))
            .exists()
    );
    assert!(
        store
            .read_slice("sess-a", second.digest.as_str(), 0, 64)
            .is_ok()
    );

    // Global cap (60) evicts oldest across sessions.
    let s_b1 = store
        .write_redacted("sess-b", b"bbbbbbbbbbbbbbbbbbbb")
        .unwrap();
    let s_b2 = store
        .write_redacted("sess-b", b"cccccccccccccccccccc")
        .unwrap();
    // Total is 20 + 20 + 20 = 60, all 3 present.
    assert!(
        store
            .read_slice("sess-a", second.digest.as_str(), 0, 64)
            .is_ok()
    );
    // Touching `second` makes `s_b1` the LRU victim when `sess-c` arrives.
    let s_c1 = store
        .write_redacted("sess-c", b"dddddddddddddddddddd")
        .unwrap();
    assert_eq!(
        store.read_slice("sess-b", s_b1.digest.as_str(), 0, 64),
        Err(SpillReadError::Unavailable)
    );
    assert!(
        store
            .read_slice("sess-a", second.digest.as_str(), 0, 64)
            .is_ok()
    );
    assert!(
        store
            .read_slice("sess-b", s_b2.digest.as_str(), 0, 64)
            .is_ok()
    );
    assert!(
        store
            .read_slice("sess-c", s_c1.digest.as_str(), 0, 64)
            .is_ok()
    );

    store.sweep_stale();
}

#[test]
fn rejects_traversal_and_invalid_digests_and_sweeps_stale_files() {
    let root = temp_spill_root("security");
    fs::create_dir_all(root.join("stale-sess")).unwrap();
    fs::write(root.join("stale-sess/old.bin"), b"stale").unwrap();
    let store = OutputSpillStore::new(root.clone());
    store.sweep_stale();
    assert!(!root.exists());

    assert!(store.write_redacted("../escape", b"hi").is_err());
    assert!(store.write_redacted("a/b", b"hi").is_err());
    assert_eq!(
        store.read_slice("sess-1", "../etc/passwd", 0, 64),
        Err(SpillReadError::InvalidInput)
    );
    assert_eq!(
        store.read_slice("sess-1", &"a".repeat(64), 0, 0),
        Err(SpillReadError::InvalidInput)
    );
    assert_eq!(
        store.read_slice("sess-1", &"a".repeat(64), 0, MAX_SLICE_BYTES + 1),
        Err(SpillReadError::InvalidInput)
    );
}
