mod support;

use std::fs;

use sage_core::error::AppError;
use sage_domain::editor::TextEncoding;
use sage_editor::{
    ABSENT_FINGERPRINT, CHUNKED_DISPLAY_LINE_BYTES, LARGE_FILE_DISABLE_HIGHLIGHT_BYTES,
    LARGE_FILE_MAX_LINE_BYTES, LargeFileProfile, MAX_SAFE_SINGLE_LINE_BYTES,
    chunk_long_lines_for_display, open_document, read_disk_baseline, recovered_buffers,
    save_direct, snapshot_buffer, stat_disk_file, version_to_replace,
};
use support::Fixture;

#[test]
fn direct_save_preserves_encodings_clears_stale_recovery_and_bypasses_quota() {
    let fixture = Fixture::new();
    let path = fixture.root.join("direct.txt");
    fs::write(&path, "caf\u{e9} \u{20ac}\r\n").unwrap();

    for (encoding, line_ending, expected) in [
        (
            TextEncoding::Utf8,
            "lf",
            b"caf\xc3\xa9 \xe2\x82\xac\n".as_slice(),
        ),
        (
            TextEncoding::Utf8WithBom,
            "crlf",
            b"\xef\xbb\xbfcaf\xc3\xa9 \xe2\x82\xac\r\n",
        ),
        (
            TextEncoding::Utf16Le,
            "crlf",
            b"\xff\xfec\0a\0f\0\xe9\0 \0\xac\x20\r\0\n\0",
        ),
    ] {
        let mut req = fixture.snapshot_request("direct.txt", "caf\u{e9} \u{20ac}\n");
        req.encoding = encoding;
        req.line_ending = line_ending.into();
        let saved = save_direct(&fixture.store, &fixture.workspace, req).unwrap();
        assert_eq!(saved.outcome, "saved");
        assert!(!saved.document.dirty);
        assert_eq!(fs::read(&path).unwrap(), expected);
        let unchanged = save_direct(
            &fixture.store,
            &fixture.workspace,
            fixture.snapshot_request("direct.txt", "caf\u{e9} \u{20ac}\n"),
        )
        .unwrap();
        assert_eq!(unchanged.outcome, "unchanged");
    }

    // Stale recovery row stays intact on conflict, then clears once direct save succeeds.
    let mut req = fixture.snapshot_request("direct.txt", "recovered\n");
    req.encoding = TextEncoding::Utf8;
    req.line_ending = "lf".into();
    snapshot_buffer(&fixture.store, &fixture.workspace, req.clone()).unwrap();
    fs::write(&path, "external\n").unwrap();
    let conflict = save_direct(&fixture.store, &fixture.workspace, req).unwrap();
    assert_eq!(conflict.outcome, "conflict");
    assert_eq!(
        recovered_buffers(&fixture.store, fixture.workspace.project_id())
            .unwrap()
            .len(),
        1
    );

    let mut fresh = fixture.snapshot_request("direct.txt", "mine\n");
    fresh.base = conflict.document.disk;
    fresh.encoding = TextEncoding::Utf8;
    fresh.line_ending = "lf".into();
    let saved = save_direct(&fixture.store, &fixture.workspace, fresh).unwrap();
    assert_eq!(saved.outcome, "saved");
    assert!(
        recovered_buffers(&fixture.store, fixture.workspace.project_id())
            .unwrap()
            .is_empty()
    );

    // Fill recovery quota to capacity; manual save_direct on another file still succeeds.
    for i in 0..sage_acp_store::MAX_DIRTY_BUFFERS {
        let name = format!("q_{i}.txt");
        fs::write(fixture.root.join(&name), "a\n").unwrap();
        let q_req = fixture.snapshot_request(&name, "b\n");
        snapshot_buffer(&fixture.store, &fixture.workspace, q_req).unwrap();
    }
    let extra = fixture.root.join("manual_save.txt");
    fs::write(&extra, "before\n").unwrap();
    let overflow_req = fixture.snapshot_request("manual_save.txt", "after\n");
    assert!(matches!(
        snapshot_buffer(&fixture.store, &fixture.workspace, overflow_req.clone()),
        Err(AppError::ResourceLimit(_))
    ));
    let manual = save_direct(&fixture.store, &fixture.workspace, overflow_req).unwrap();
    assert_eq!(manual.outcome, "saved");
    assert_eq!(fs::read_to_string(&extra).unwrap(), "after\n");

    // Sanity-check buffered save path remains operational (and frees a recovery slot).
    assert_eq!(fixture.save("q_0.txt").unwrap().outcome, "saved");

    // Refused encoding save persists dirty recovery buffer immediately.
    let mut bad_enc = fixture.snapshot_request("direct.txt", "\u{7d42}\n");
    bad_enc.encoding = TextEncoding::Windows1252;
    assert!(save_direct(&fixture.store, &fixture.workspace, bad_enc).is_err());
    let kept = fixture.open("direct.txt").unwrap();
    assert!(kept.dirty);
    assert_eq!(kept.buffer.content, "\u{7d42}\n");
    fixture.assert_no_temps();
}

#[test]
fn direct_create_persists_recovery_on_failure_and_conflict() {
    let fixture = Fixture::new();

    // 1. New-file direct save with UTF-16LE + CRLF writes encoded bytes cleanly.
    let created_res = fixture.resource("created/new_utf16.txt");
    let created_base = version_to_replace(&fixture.workspace, &created_res).unwrap();
    assert_eq!(created_base.fingerprint, ABSENT_FINGERPRINT);
    let mut create_req = sage_domain::editor::BufferSnapshotRequest {
        resource: created_res,
        base: created_base,
        line_ending: "crlf".into(),
        encoding: TextEncoding::Utf16Le,
        content: "hi\n".into(),
        revision: 1,
    };
    let saved = save_direct(&fixture.store, &fixture.workspace, create_req.clone()).unwrap();
    assert_eq!(saved.outcome, "saved");
    assert_eq!(
        fs::read(fixture.root.join("created/new_utf16.txt")).unwrap(),
        b"\xff\xfeh\0i\0\r\0\n\0"
    );
    assert!(
        recovered_buffers(&fixture.store, fixture.workspace.project_id())
            .unwrap()
            .is_empty()
    );

    // 2. Concurrent create conflict keeps unsaved buffer in recovery.
    let raced_res = fixture.resource("raced.txt");
    let raced_base = version_to_replace(&fixture.workspace, &raced_res).unwrap();
    fs::write(fixture.root.join("raced.txt"), "external\n").unwrap();
    create_req.resource = raced_res;
    create_req.base = raced_base;
    create_req.encoding = TextEncoding::Utf8;
    create_req.line_ending = "lf".into();
    create_req.content = "mine\n".into();
    let conflict = save_direct(&fixture.store, &fixture.workspace, create_req).unwrap();
    assert_eq!(conflict.outcome, "conflict");
    let rec = recovered_buffers(&fixture.store, fixture.workspace.project_id()).unwrap();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].resource.relative_path, "raced.txt");

    // 3. Create failure (e.g. target replaced by directory) persists unsaved buffer via persist_on_failure.
    let blocked_res = fixture.resource("blocked/target.txt");
    let blocked_base = version_to_replace(&fixture.workspace, &blocked_res).unwrap();
    fs::create_dir_all(fixture.root.join("blocked/target.txt")).unwrap();
    let blocked_req = sage_domain::editor::BufferSnapshotRequest {
        resource: blocked_res,
        base: blocked_base,
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "unsaved new file\n".into(),
        revision: 1,
    };
    assert!(save_direct(&fixture.store, &fixture.workspace, blocked_req).is_err());
    let rec = recovered_buffers(&fixture.store, fixture.workspace.project_id()).unwrap();
    assert!(
        rec.iter()
            .any(|row| row.resource.relative_path == "blocked/target.txt"),
        "create failure must persist recovery buffer"
    );
    fixture.assert_no_temps();
}

#[test]
fn dirty_four_mib_reload_preserves_disk_baseline_and_stat_fast_path() {
    let fixture = Fixture::new();
    let path = fixture.root.join("four_mib.txt");
    let baseline_line = "0123456789abcdef\n";
    let baseline_text = baseline_line.repeat((4 * 1024 * 1024) / baseline_line.len());
    assert!(baseline_text.len() > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES);
    fs::write(&path, baseline_text.replace('\n', "\r\n")).unwrap();

    let resource = fixture.resource("four_mib.txt");
    let stat_before = stat_disk_file(&fixture.workspace, &resource)
        .unwrap()
        .unwrap();
    let mut dirty_req = fixture.snapshot_request("four_mib.txt", &format!("{baseline_text}edit\n"));
    dirty_req.revision = 1;
    snapshot_buffer(&fixture.store, &fixture.workspace, dirty_req).unwrap();

    let reopened = open_document(&fixture.store, &fixture.workspace, &resource).unwrap();
    assert!(reopened.dirty);
    assert!(reopened.buffer.content.ends_with("edit\n"));

    let baseline = read_disk_baseline(&fixture.workspace, &resource)
        .unwrap()
        .expect("4 MiB disk baseline must not hit 2 MiB cap");
    assert_eq!(baseline.line_ending, "crlf");
    assert_eq!(baseline.content, baseline_text);
    assert_eq!(
        stat_disk_file(&fixture.workspace, &resource).unwrap(),
        Some(stat_before)
    );

    fs::write(&path, format!("{baseline_text}changed\r\n")).unwrap();
    let stat_after = stat_disk_file(&fixture.workspace, &resource)
        .unwrap()
        .unwrap();
    assert_ne!(stat_before, stat_after);
}

#[test]
fn large_file_mode_and_five_mib_single_line_chunking_contracts() {
    let small = LargeFileProfile::inspect_str("fn main() {}\n");
    assert!(!small.plain_text && !small.chunked_single_line);

    let many_lines = "x\n".repeat(LARGE_FILE_DISABLE_HIGHLIGHT_BYTES / 2 + 16);
    let large = LargeFileProfile::inspect_str(&many_lines);
    assert!(large.plain_text && !large.chunked_single_line);

    let medium_long_line = "a".repeat(LARGE_FILE_MAX_LINE_BYTES + 1);
    let long_profile = LargeFileProfile::inspect_str(&medium_long_line);
    assert!(long_profile.plain_text && !long_profile.chunked_single_line);

    let five_mb_unit = "var a=1;console.log('中');";
    let five_mb = five_mb_unit.repeat((5 * 1024 * 1024) / five_mb_unit.len() + 1);
    assert!(five_mb.len() > 5 * 1024 * 1024);
    let minified = LargeFileProfile::inspect_str(&five_mb);
    assert!(minified.plain_text && minified.chunked_single_line);
    assert!(minified.max_line_bytes > MAX_SAFE_SINGLE_LINE_BYTES);

    let chunked = chunk_long_lines_for_display(&five_mb, CHUNKED_DISPLAY_LINE_BYTES);
    assert!(
        chunked
            .lines()
            .all(|line| line.len() <= CHUNKED_DISPLAY_LINE_BYTES)
    );
    assert_eq!(chunked.replace('\n', ""), five_mb);
}
