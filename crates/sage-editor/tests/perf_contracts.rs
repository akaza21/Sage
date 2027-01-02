mod support;

use std::{
    borrow::Cow,
    fs::{self, OpenOptions},
    io::Write as _,
    sync::{Arc, Barrier},
    thread,
};

use sage_domain::editor::TextEncoding;
use sage_editor::{
    ABSENT_FINGERPRINT, ConditionalOpen, LineRangeEdit, MAX_RANGE_EDIT_PAYLOAD_BYTES,
    MAX_RANGE_EDITS, RangePatchFallback, RangeSaveOutcome, RangeSaveRequest, RevisionSnapshotSlot,
    SaveFormatOptions, TextRangeEdit, TrustedStatHint, apply_verified_range_edits,
    canonicalize_editor_content_checked, compute_single_range_edit, open_document_if_changed,
    open_document_with_stat, recovered_buffers, resolve_line_range_edits, save_direct,
    save_direct_checked_with_stat, save_ranges_direct_with_stat, should_use_range_edits,
    snapshot_buffer,
};
use sage_workspace::content_fingerprint;
use support::Fixture;

#[test]
fn format_cow_and_canonicalize_avoid_clones_when_unchanged_and_match_format() {
    let cases = [
        (
            SaveFormatOptions::default(),
            "alpha  \nbeta\t",
            "alpha  \nbeta\t",
            false,
            true,
        ),
        (
            SaveFormatOptions {
                trim_trailing_whitespace: true,
                insert_final_newline: true,
            },
            "alpha\nbeta\n",
            "alpha\nbeta\n",
            false,
            true,
        ),
        (
            SaveFormatOptions {
                trim_trailing_whitespace: true,
                insert_final_newline: true,
            },
            "alpha \r\nbeta\t",
            "alpha\r\nbeta\n",
            true,
            false,
        ),
        (
            SaveFormatOptions {
                trim_trailing_whitespace: true,
                insert_final_newline: true,
            },
            "   \t",
            "",
            true,
            false,
        ),
        (
            SaveFormatOptions {
                trim_trailing_whitespace: false,
                insert_final_newline: true,
            },
            "alpha",
            "alpha\n",
            true,
            false,
        ),
        (
            SaveFormatOptions {
                trim_trailing_whitespace: true,
                insert_final_newline: true,
            },
            "",
            "",
            false,
            true,
        ),
    ];
    for (opts, input, expected, expected_changed, expected_borrowed) in cases {
        let (cow, changed) = opts.format_cow(input);
        assert_eq!(&*cow, expected);
        assert_eq!(changed, expected_changed);
        assert_eq!(matches!(cow, Cow::Borrowed(_)), expected_borrowed);
        assert_eq!(opts.format(input), expected);
        let (owned, owned_changed) = opts.format_owned(input.to_owned());
        assert_eq!(owned, expected);
        assert_eq!(owned_changed, expected_changed);
    }

    assert_eq!(
        canonicalize_editor_content_checked("a\nb\n".into(), "lf"),
        ("a\nb\n".into(), false)
    );
    assert_eq!(
        canonicalize_editor_content_checked("a\r\nb\n".into(), "mixed"),
        ("a\r\nb\n".into(), false)
    );
    assert_eq!(
        canonicalize_editor_content_checked("a\r\nb\r\n".into(), "crlf"),
        ("a\nb\n".into(), true)
    );
}

#[test]
fn revision_snapshot_slot_deduplicates_concurrent_flattens_and_bounds_memory() {
    let slot = RevisionSnapshotSlot::new();
    let rev1 = slot.capture(1, "hello ".to_owned());
    let barrier = Arc::new(Barrier::new(4));

    let handles: Vec<_> = (0..4)
        .map(|_| {
            let cap = rev1.clone();
            let b = Arc::clone(&barrier);
            thread::spawn(move || {
                b.wait();
                cap.materialize_with(|s| format!("{s}world"))
            })
        })
        .collect();
    let outputs: Vec<Arc<str>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(slot.materialization_count(), 1);
    for out in &outputs {
        assert_eq!(&**out, "hello world");
        assert!(Arc::ptr_eq(&outputs[0], out));
    }
    assert_eq!(slot.cached_bytes(), "hello world".len());

    // Advancing revision replaces the single slot; stale rev1 does not regress rev2.
    let rev2 = slot.capture(2, "newer".to_owned());
    let text2 = rev2.materialize_display();
    assert_eq!(&*text2, "newer");
    assert_eq!(slot.materialization_count(), 2);
    assert_eq!(slot.get(1), None);
    assert_eq!(slot.get(2).as_deref(), Some("newer"));
    assert_eq!(&*rev1.materialize_with(|_| "stale".into()), "stale");
    assert_eq!(slot.get(2).as_deref(), Some("newer"));

    slot.clear();
    assert_eq!(slot.cached_bytes(), 0);
    assert_eq!(slot.get(2), None);
}

#[test]
fn checked_direct_save_reports_transform_and_preserves_utf8_single_pass_parity() {
    let fixture = Fixture::new();
    let path = fixture.root.join("checked.txt");
    fs::write(&path, "start\n").unwrap();

    let req = fixture.snapshot_request("checked.txt", "clean\n");
    let untransformed = save_direct_checked_with_stat(
        &fixture.store,
        &fixture.workspace,
        req,
        SaveFormatOptions {
            trim_trailing_whitespace: true,
            insert_final_newline: true,
        },
    )
    .unwrap();
    assert_eq!(untransformed.result.outcome, "saved");
    assert!(!untransformed.content_transformed);
    assert_eq!(
        untransformed.result.document.disk.fingerprint,
        content_fingerprint(b"clean\n")
    );

    let req = fixture.snapshot_request("checked.txt", "dirty  ");
    let transformed = save_direct_checked_with_stat(
        &fixture.store,
        &fixture.workspace,
        req,
        SaveFormatOptions {
            trim_trailing_whitespace: true,
            insert_final_newline: true,
        },
    )
    .unwrap();
    assert_eq!(transformed.result.outcome, "saved");
    assert!(transformed.content_transformed);
    assert_eq!(fs::read_to_string(&path).unwrap(), "dirty\n");
    assert_eq!(fixture.save("checked.txt").unwrap().outcome, "unchanged");
    fixture.assert_no_temps();
}

#[test]
fn range_patch_validates_bounds_utf8_lines_conflicts_and_matches_full_save() {
    let base = "caf\u{e9}\nline2\n\u{7d42}\n";
    // Line-range replacement resolves exact UTF-8 byte bounds.
    let line_edits = resolve_line_range_edits(
        base,
        &[LineRangeEdit {
            start_line: 1,
            end_line: 2,
            text: "LINE-TWO\n".into(),
        }],
    )
    .unwrap();
    let expected = "caf\u{e9}\nLINE-TWO\n\u{7d42}\n";
    let patched = apply_verified_range_edits(
        base,
        &line_edits,
        expected.len() as u64,
        &content_fingerprint(expected.as_bytes()),
    )
    .unwrap();
    assert_eq!(patched, expected);

    // Table-driven fallback cases: char boundary, overlap, out-of-range, caps, hash/len mismatch.
    let too_many: Vec<_> = (0..=MAX_RANGE_EDITS)
        .map(|_| TextRangeEdit {
            start: 0,
            end: 0,
            text: String::new(),
        })
        .collect();
    let oversized = vec![TextRangeEdit {
        start: 0,
        end: 0,
        text: "x".repeat(MAX_RANGE_EDIT_PAYLOAD_BYTES + 1),
    }];
    type FallbackCase = (
        Vec<TextRangeEdit>,
        u64,
        &'static str,
        fn(&RangePatchFallback) -> bool,
    );
    let fallback_cases: Vec<FallbackCase> = vec![
        (
            vec![TextRangeEdit {
                start: 4,
                end: 5,
                text: "e".into(),
            }],
            base.len() as u64,
            "",
            |err| matches!(err, RangePatchFallback::NotCharBoundary { .. }),
        ),
        (
            vec![
                TextRangeEdit {
                    start: 5,
                    end: 10,
                    text: "a".into(),
                },
                TextRangeEdit {
                    start: 8,
                    end: 10,
                    text: "b".into(),
                },
            ],
            base.len() as u64,
            "",
            |err| matches!(err, RangePatchFallback::OverlappingOrUnsorted { .. }),
        ),
        (
            vec![TextRangeEdit {
                start: 0,
                end: base.len() as u64 + 1,
                text: String::new(),
            }],
            0,
            "",
            |err| matches!(err, RangePatchFallback::InvalidRange { .. }),
        ),
        (too_many, base.len() as u64, "", |err| {
            matches!(err, RangePatchFallback::TooManyEdits { .. })
        }),
        (oversized, 0, "", |err| {
            matches!(err, RangePatchFallback::PayloadTooLarge { .. })
        }),
        (line_edits.clone(), expected.len() as u64 + 1, "", |err| {
            matches!(err, RangePatchFallback::ResultLengthMismatch { .. })
        }),
        (line_edits, expected.len() as u64, "bad-fp", |err| {
            matches!(err, RangePatchFallback::ResultFingerprintMismatch)
        }),
    ];
    for (edits, exp_len, exp_fp, check) in fallback_cases {
        let err = apply_verified_range_edits(base, &edits, exp_len, exp_fp).unwrap_err();
        assert!(check(&err), "unexpected fallback: {err:?}");
    }
    assert!(matches!(
        resolve_line_range_edits(
            base,
            &[LineRangeEdit {
                start_line: 0,
                end_line: 99,
                text: String::new(),
            }]
        ),
        Err(RangePatchFallback::LineOutOfBounds { .. })
    ));
    assert!(!should_use_range_edits(
        10,
        &[TextRangeEdit {
            start: 0,
            end: 10,
            text: "replacement-bigger-than-half".into(),
        }]
    ));

    // Real-disk range save parity (UTF-8 CRLF & UTF-16LE), conflict safety, and fallback safety.
    let fixture = Fixture::new();
    for (name, encoding, line_ending) in [
        ("utf8.txt", TextEncoding::Utf8, "crlf"),
        ("utf16.txt", TextEncoding::Utf16Le, "crlf"),
    ] {
        let path = fixture.root.join(name);
        fs::write(&path, "prefix caf\u{e9} suffix\n").unwrap();
        let mut init = fixture.snapshot_request(name, "prefix caf\u{e9} suffix\n");
        init.encoding = encoding;
        init.line_ending = line_ending.into();
        let saved_init = save_direct(&fixture.store, &fixture.workspace, init).unwrap();

        let next_text = "prefix tea suffix\n";
        let edit = compute_single_range_edit("prefix caf\u{e9} suffix\n", next_text).unwrap();
        let outcome = save_ranges_direct_with_stat(
            &fixture.store,
            &fixture.workspace,
            RangeSaveRequest {
                resource: fixture.resource(name),
                base: saved_init.document.disk.clone(),
                line_ending: line_ending.into(),
                encoding,
                revision: 2,
                format: SaveFormatOptions::default(),
                expected_text_fingerprint: content_fingerprint(next_text.as_bytes()),
                expected_text_byte_len: next_text.len() as u64,
                edits: vec![edit],
            },
        )
        .unwrap();
        let RangeSaveOutcome::Saved(saved) = outcome else {
            panic!("expected Saved, got {outcome:?}");
        };
        assert_eq!(saved.result.outcome, "saved");
        assert!(!saved.content_transformed);
        let range_bytes = fs::read(&path).unwrap();

        // Compare byte-for-byte against a full direct save of the same text.
        let mut full = fixture.snapshot_request(name, next_text);
        full.encoding = encoding;
        full.line_ending = line_ending.into();
        let full_saved = save_direct(&fixture.store, &fixture.workspace, full).unwrap();
        assert_eq!(full_saved.outcome, "unchanged");
        assert_eq!(fs::read(&path).unwrap(), range_bytes);
    }

    // Stale base and malformed range leave disk and recovery untouched.
    let target = fixture.root.join("conflict.txt");
    fs::write(&target, "original\n").unwrap();
    let opened = fixture.open("conflict.txt").unwrap();
    let mut rec_req = fixture.snapshot_request("conflict.txt", "unsaved\n");
    rec_req.base = opened.disk.clone();
    snapshot_buffer(&fixture.store, &fixture.workspace, rec_req).unwrap();

    let bad = save_ranges_direct_with_stat(
        &fixture.store,
        &fixture.workspace,
        RangeSaveRequest {
            resource: fixture.resource("conflict.txt"),
            base: opened.disk.clone(),
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 2,
            format: SaveFormatOptions::default(),
            expected_text_fingerprint: "wrong".into(),
            expected_text_byte_len: 9,
            edits: vec![],
        },
    )
    .unwrap();
    assert!(matches!(
        bad,
        RangeSaveOutcome::Fallback(RangePatchFallback::ResultFingerprintMismatch)
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");
    assert_eq!(
        recovered_buffers(&fixture.store, fixture.workspace.project_id())
            .unwrap()
            .len(),
        1
    );

    fs::write(&target, "external\n").unwrap();
    let stale = save_ranges_direct_with_stat(
        &fixture.store,
        &fixture.workspace,
        RangeSaveRequest {
            resource: fixture.resource("conflict.txt"),
            base: opened.disk,
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 2,
            format: SaveFormatOptions::default(),
            expected_text_fingerprint: content_fingerprint(b"original\n"),
            expected_text_byte_len: 9,
            edits: vec![],
        },
    )
    .unwrap();
    assert!(matches!(
        stale,
        RangeSaveOutcome::BaseConflict { deleted: false, .. }
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), "external\n");
    assert_eq!(
        recovered_buffers(&fixture.store, fixture.workspace.project_id())
            .unwrap()
            .len(),
        1
    );

    let absent_base = RangeSaveRequest {
        resource: fixture.resource("conflict.txt"),
        base: sage_domain::editor::DocumentVersion {
            fingerprint: ABSENT_FINGERPRINT.into(),
            byte_len: 0,
            modified_at: None,
        },
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        revision: 3,
        format: SaveFormatOptions::default(),
        expected_text_fingerprint: String::new(),
        expected_text_byte_len: 0,
        edits: vec![],
    };
    assert!(matches!(
        save_ranges_direct_with_stat(&fixture.store, &fixture.workspace, absent_base).unwrap(),
        RangeSaveOutcome::Fallback(RangePatchFallback::BaseMismatch)
    ));
    fixture.assert_no_temps();
}

#[test]
fn conditional_open_skips_unchanged_detects_same_mtime_rewrite_deletion_and_dirty_recovery() {
    let fixture = Fixture::new();
    let path = fixture.root.join("cond.txt");
    fs::write(&path, "aaaa\n").unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    let resource = fixture.resource("cond.txt");
    let (doc, stat) =
        open_document_with_stat(&fixture.store, &fixture.workspace, &resource).unwrap();
    let stat = stat.unwrap();

    // Unchanged with trusted stat hint and without trusted stat hint.
    let hint = TrustedStatHint {
        stat,
        version: &doc.disk,
        line_ending: &doc.line_ending,
        encoding: doc.encoding,
    };
    assert!(matches!(
        open_document_if_changed(
            &fixture.store,
            &fixture.workspace,
            &resource,
            Some(&doc.disk),
            Some(hint)
        )
        .unwrap(),
        ConditionalOpen::Unchanged { .. }
    ));
    assert!(matches!(
        open_document_if_changed(
            &fixture.store,
            &fixture.workspace,
            &resource,
            Some(&doc.disk),
            None
        )
        .unwrap(),
        ConditionalOpen::Unchanged { .. }
    ));

    // Same-size, same-mtime rewrite without trusted stat MUST return Changed.
    let mut file = OpenOptions::new().write(true).open(&path).unwrap();
    file.write_all(b"bbbb\n").unwrap();
    file.sync_all().unwrap();
    file.set_modified(mtime).unwrap();
    drop(file);

    let changed = open_document_if_changed(
        &fixture.store,
        &fixture.workspace,
        &resource,
        Some(&doc.disk),
        None,
    )
    .unwrap();
    let ConditionalOpen::Changed { document, .. } = changed else {
        panic!("same-mtime overwrite must be detected as Changed");
    };
    assert_eq!(document.buffer.content, "bbbb\n");

    // Durable dirty buffer always returns Changed even when disk matches known_base.
    let dirty_req = fixture.snapshot_request("cond.txt", "dirty\n");
    snapshot_buffer(&fixture.store, &fixture.workspace, dirty_req).unwrap();
    let dirty_open = open_document_if_changed(
        &fixture.store,
        &fixture.workspace,
        &resource,
        Some(&document.disk),
        None,
    )
    .unwrap();
    assert!(matches!(
        dirty_open,
        ConditionalOpen::Changed { document, .. } if document.dirty && document.buffer.content == "dirty\n"
    ));

    // Clean external deletion returns Deleted.
    sage_editor::discard_document(&fixture.store, &fixture.workspace, &resource).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        open_document_if_changed(
            &fixture.store,
            &fixture.workspace,
            &resource,
            Some(&document.disk),
            None
        )
        .unwrap(),
        ConditionalOpen::Deleted
    ));
}
