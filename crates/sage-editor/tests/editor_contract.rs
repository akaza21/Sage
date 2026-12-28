mod support;

use std::fs;

use sage_core::error::AppError;
use sage_domain::editor::{BufferRebaseRequest, TextEncoding};
use sage_editor::{
    DiskReplace, EditorPersistence, SaveFormatOptions, discard_document, open_document,
    read_for_replace, rebase_buffer, recover_pending_saves, recovered_buffers, replace_on_disk,
    replaced_file_text, revert_document, snapshot_buffer,
};
use sage_workspace::MAX_EDITABLE_BYTES;

use support::Fixture;

#[test]
fn editable_text_is_utf8_and_bounded_on_disk_and_after_encoding() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    for (contents, message) in [(b"\xff\x01".as_slice(), "valid UTF-8"), (b"a\0b", "binary")] {
        fs::write(&path, contents).unwrap();
        let error = fixture.open("text").unwrap_err().to_string().to_lowercase();
        assert!(error.contains(&message.to_lowercase()), "{error}");
    }

    let cap = MAX_EDITABLE_BYTES as usize;
    fs::write(&path, vec![b'a'; cap]).unwrap();
    let disk = fixture.open("text").unwrap().disk;
    assert_eq!(disk.byte_len, MAX_EDITABLE_BYTES);
    fs::write(&path, vec![b'a'; cap + 1]).unwrap();
    assert!(matches!(
        fixture.open("text"),
        Err(AppError::ResourceLimit(_))
    ));

    fs::write(&path, "old\r\n").unwrap();
    let mut snapshot = fixture.snapshot_request("text", &"\n".repeat(cap / 2));
    let admitted = snapshot_buffer(&fixture.store, &fixture.workspace, snapshot.clone()).unwrap();
    assert!(admitted.dirty);
    snapshot.revision += 1;
    snapshot.content.push('x');
    assert!(matches!(
        snapshot_buffer(&fixture.store, &fixture.workspace, snapshot),
        Err(AppError::ResourceLimit(_))
    ));
    assert_eq!(fixture.open("text").unwrap().buffer.revision, 1);
}

#[test]
fn formatted_save_round_trips_unicode_and_crlf_then_settles_recovery() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    fs::write(&path, "\u{feff}start\r\n").unwrap();
    let format = SaveFormatOptions {
        trim_trailing_whitespace: true,
        insert_final_newline: true,
    };
    let mut snapshot = fixture.snapshot_request("text", "caf\u{e9} \n\u{7d42}\t");
    snapshot.content = format.format(&snapshot.content);
    snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
    let saved = fixture.save("text").unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "\u{feff}caf\u{e9}\r\n\u{7d42}\r\n"
    );
    assert_eq!(saved.document.buffer.content, "caf\u{e9}\n\u{7d42}\n");
    assert!(!saved.document.dirty);
    assert_eq!(fixture.save("text").unwrap().outcome, "unchanged");
    fixture.assert_no_temps();
}

#[test]
fn every_encoding_keeps_the_text_or_refuses_to_write_it() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    let write = |text: &str, encoding| {
        let mut snapshot = fixture.snapshot_request("text", text);
        snapshot.encoding = encoding;
        snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
        fixture.save_with("text", encoding)
    };
    fs::write(&path, "caf\u{e9} \u{20ac}\r\n").unwrap();
    for (encoding, bytes) in [
        (TextEncoding::Windows1252, b"caf\xe9 \x80\r\n".as_slice()),
        (
            TextEncoding::Utf16Le,
            b"\xff\xfec\0a\0f\0\xe9\0 \0\xac\x20\r\0\n\0",
        ),
        (
            TextEncoding::Utf8WithBom,
            b"\xef\xbb\xbfcaf\xc3\xa9 \xe2\x82\xac\r\n",
        ),
        (TextEncoding::Utf8, b"caf\xc3\xa9 \xe2\x82\xac\r\n"),
    ] {
        assert_eq!(
            write("caf\u{e9} \u{20ac}\n", encoding).unwrap().outcome,
            "saved"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let opened = fixture.open("text").unwrap();
        assert_eq!(opened.encoding, encoding);
        assert_eq!(opened.buffer.content, "caf\u{e9} \u{20ac}\n");
        assert!(!opened.dirty);
    }
    let before = fs::read(&path).unwrap();
    for (text, reason) in [
        ("\u{7d42}\n", "can't be written"),
        ("\u{c3}\u{a9}\n", "read as UTF-8"),
    ] {
        let refused = write(text, TextEncoding::Windows1252).unwrap_err();
        assert!(refused.to_string().contains(reason), "{refused}");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fixture.open("text").unwrap().buffer.content, text);
    }
    write("\u{7d42}\n", TextEncoding::Utf8).unwrap();
    let mut snapshot = fixture.snapshot_request("text", "\u{7d42}\n");
    snapshot.encoding = TextEncoding::Windows1252;
    assert!(snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).is_err());
    let unsaved = recovered_buffers(&fixture.store, fixture.workspace.project_id()).unwrap();
    assert!(unsaved.is_empty());
    fixture.assert_no_temps();
}

#[test]
fn external_changes_are_preserved_until_the_current_version_is_rebased() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    fs::write(&path, "old\n").unwrap();
    let snapshot = fixture.snapshot_request("text", "mine\n");
    snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
    fs::write(&path, "new\n").unwrap();
    let conflict = fixture.save("text").unwrap();
    assert_eq!(conflict.outcome, "conflict");
    assert_eq!(conflict.document.buffer.content, "mine\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");

    let mut request = BufferRebaseRequest {
        resource: fixture.resource("text"),
        expected_disk: conflict.document.disk,
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "mine\n".into(),
        revision: 2,
    };
    fs::write(&path, "yet\n").unwrap();
    let conflict = rebase_buffer(&fixture.store, &fixture.workspace, request.clone()).unwrap();
    assert_eq!(conflict.outcome, "conflict");
    assert_eq!(conflict.document.buffer.revision, 1);
    request.expected_disk = conflict.document.disk;
    let rebased = rebase_buffer(&fixture.store, &fixture.workspace, request).unwrap();
    assert_eq!(rebased.outcome, "rebased");
    assert_eq!(fixture.save("text").unwrap().outcome, "saved");
    assert_eq!(fs::read_to_string(path).unwrap(), "mine\n");
}

#[test]
fn deleted_file_retains_edits_and_only_an_opened_resource_can_be_recreated() {
    let fixture = Fixture::new();
    let other_project = Fixture::new();
    let path = fixture.root.join("docs/text");
    fs::create_dir(fixture.root.join("docs")).unwrap();
    fs::write(&path, "old\n").unwrap();
    let snapshot = fixture.snapshot_request("docs/text", "mine\n");
    fs::remove_file(&path).unwrap();
    fs::remove_dir(fixture.root.join("docs")).unwrap();

    let (other_store, other_ws) = (&other_project.store, &other_project.workspace);
    assert!(snapshot_buffer(other_store, other_ws, snapshot.clone()).is_err());
    snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
    let resource = fixture.resource("docs/text");
    let deleted = revert_document(&fixture.store, &fixture.workspace, &resource).unwrap();
    assert_eq!(deleted.conflict.unwrap().kind, "deleted");
    assert_eq!(deleted.buffer.content, "mine\n");
    let mut request = BufferRebaseRequest {
        resource,
        expected_disk: deleted.disk,
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "mine\n".into(),
        revision: 2,
    };
    assert!(rebase_buffer(other_store, other_ws, request.clone()).is_err());
    let rebased = rebase_buffer(&fixture.store, &fixture.workspace, request.clone()).unwrap();
    assert_eq!(rebased.outcome, "rebased");
    assert_eq!(fixture.save("docs/text").unwrap().outcome, "saved");
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");

    request.revision += 1;
    request.expected_disk = fixture.open("docs/text").unwrap().disk;
    request.content = "unsaved\n".into();
    rebase_buffer(&fixture.store, &fixture.workspace, request).unwrap();
    let discarded = discard_document(
        &fixture.store,
        &fixture.workspace,
        &fixture.resource("docs/text"),
    )
    .unwrap();
    assert!(!discarded.dirty);
    assert_eq!(discarded.buffer.content, "mine\n");
}

#[test]
fn recovery_is_repeatable_before_and_after_the_install() {
    for installed in [false, true] {
        let fixture = Fixture::new();
        let path = fixture.root.join("text");
        fs::write(&path, "old\n").unwrap();
        let snapshot = fixture.snapshot_request("text", "new\n");
        snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
        let project = fixture.workspace.project_id();
        let resource = fixture.resource("text");
        let temp = ".text.sage-recovery.tmp";
        fixture
            .store
            .set_editor_pending_temp(project, &resource, temp)
            .unwrap();
        fs::write(fixture.root.join(temp), "new\n").unwrap();
        let expected_disk = if installed { "new\n" } else { "old\n" };
        fs::write(&path, expected_disk).unwrap();

        for _ in 0..2 {
            recover_pending_saves(&fixture.store, &fixture.workspace).unwrap();
            let recovered = recovered_buffers(&fixture.store, project).unwrap();
            assert_eq!(recovered.len(), usize::from(!installed));
            assert_eq!(fixture.open("text").unwrap().buffer.content, "new\n");
            assert_eq!(fs::read_to_string(&path).unwrap(), expected_disk);
            fixture.assert_no_temps();
        }
    }
}

#[test]
fn replace_refuses_stale_and_invalid_edits_and_retries_atomically() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    let resource = fixture.resource("text");
    fs::write(&path, "\u{feff}old\r\n").unwrap();
    let original = read_for_replace(&fixture.store, &fixture.workspace, &resource).unwrap();
    assert!(replaced_file_text(&original.content, "broken", &original.line_ending).is_err());
    let outcome = replace_on_disk(
        &fixture.store,
        &fixture.workspace,
        &resource,
        &original.fingerprint,
        |text| {
            fs::write(&path, "\u{feff}yet\r\n").unwrap();
            Ok((text.replace("old", "new"), 1))
        },
    )
    .unwrap();
    assert_eq!(outcome, DiskReplace::Stale);
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}yet\r\n");
    fixture.assert_no_temps();
    let recovered = recovered_buffers(&fixture.store, fixture.workspace.project_id()).unwrap();
    assert!(recovered.is_empty());

    let latest = read_for_replace(&fixture.store, &fixture.workspace, &resource).unwrap();
    let outcome = replace_on_disk(
        &fixture.store,
        &fixture.workspace,
        &resource,
        &latest.fingerprint,
        |text| Ok((text.replace("yet", "new"), 1)),
    )
    .unwrap();
    let DiskReplace::Written {
        count: 1,
        fingerprint,
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}new\r\n");
    assert_eq!(fixture.open("text").unwrap().disk.fingerprint, fingerprint);
    fixture.assert_no_temps();
}

#[test]
fn a_replace_and_its_undo_keep_the_encoding() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    let resource = fixture.resource("text");
    let utf16 = |text: &str| -> Vec<u8> {
        let units = text.encode_utf16().flat_map(u16::to_le_bytes);
        [0xff, 0xfe].into_iter().chain(units).collect()
    };
    for (before, after) in [
        (b"caf\xe9\r\n".to_vec(), b"tea\r\n".to_vec()),
        (utf16("caf\u{e9}\r\n"), utf16("tea\r\n")),
    ] {
        fs::write(&path, &before).unwrap();
        for (from, to, expected) in [("caf\u{e9}", "tea", &after), ("tea", "caf\u{e9}", &before)] {
            let source = read_for_replace(&fixture.store, &fixture.workspace, &resource).unwrap();
            let edit = |text: &str| Ok((text.replace(from, to), 1));
            let (store, workspace) = (&fixture.store, &fixture.workspace);
            replace_on_disk(store, workspace, &resource, &source.fingerprint, edit).unwrap();
            assert_eq!(&fs::read(&path).unwrap(), expected);
        }
    }
}

#[test]
fn a_file_with_the_longest_name_is_saved() {
    let fixture = Fixture::new();
    let name = "\u{e9}".repeat(127);
    fs::write(fixture.root.join(&name), "old").unwrap();
    let request = fixture.snapshot_request(&name, "new");
    snapshot_buffer(&fixture.store, &fixture.workspace, request).unwrap();
    fixture.save(&name).unwrap();
    assert_eq!(fs::read_to_string(fixture.root.join(&name)).unwrap(), "new");
    fixture.assert_no_temps();
}

#[test]
fn mixed_line_endings_stay_as_they_are_through_edits_restarts_and_replaces() {
    let fixture = Fixture::new();
    let path = fixture.root.join("text");
    fs::write(&path, "one \r\ntwo\nthree\r\n").unwrap();
    let mut snapshot = fixture.snapshot_request("text", "one \r\ntwo!\nnew\nthree\r\n");
    let format = SaveFormatOptions {
        trim_trailing_whitespace: true,
        insert_final_newline: true,
    };
    snapshot.content = format.format(&snapshot.content);
    snapshot_buffer(&fixture.store, &fixture.workspace, snapshot).unwrap();
    let reopened = fixture.open("text").unwrap();
    assert_eq!((&*reopened.line_ending, reopened.dirty), ("mixed", true));
    fixture.save("text").unwrap();
    let saved = "one\r\ntwo!\nnew\nthree\r\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);

    let resource = fixture.resource("text");
    let source = read_for_replace(&fixture.store, &fixture.workspace, &resource).unwrap();
    let replace = |from: &str, to: &str| {
        let edit = |text: &str| Ok((text.replace(from, to), 1));
        let (store, workspace) = (&fixture.store, &fixture.workspace);
        replace_on_disk(store, workspace, &resource, &source.fingerprint, edit)
    };
    assert!(replace("one\r", "one").is_err());
    replace("one", "1").unwrap();
    let replaced = saved.replace("one", "1");
    assert_eq!(fs::read_to_string(&path).unwrap(), replaced);
}

#[test]
fn path_admission_keeps_edits_inside_the_workspace() {
    let fixture = Fixture::new();
    let outside = Fixture::new();
    let outside_path = outside.root.join("victim");
    fs::write(&outside_path, "unchanged").unwrap();
    fs::create_dir(fixture.root.join(".git")).unwrap();
    fs::write(fixture.root.join(".git/config"), "old").unwrap();

    let mut wrong_root = outside.resource("victim");
    wrong_root.root_id = "bad".into();
    for resource in [wrong_root, fixture.resource("../victim")] {
        assert!(open_document(&fixture.store, &fixture.workspace, &resource).is_err());
    }
    let git_config = fixture.resource(".git/config");
    assert!(read_for_replace(&fixture.store, &fixture.workspace, &git_config).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_path, fixture.root.join("link")).unwrap();
        assert!(fixture.open("link").is_err());
        assert!(fixture.save("link").is_err());
    }
    #[cfg(windows)]
    {
        // NTFS directory junction pointing outside the project must never admit open/save/recreate.
        let junction = fixture.root.join("junc");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.root.path())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
        assert!(fixture.open("junc/victim").is_err());
        assert!(fixture.save("junc/victim").is_err());

        // Held handle without FILE_SHARE_DELETE fails save cleanly while retaining buffered edits.
        use std::os::windows::fs::OpenOptionsExt;
        let held_path = fixture.root.join("held.txt");
        fs::write(&held_path, "orig\n").unwrap();
        let req = fixture.snapshot_request("held.txt", "edited\n");
        snapshot_buffer(&fixture.store, &fixture.workspace, req).unwrap();
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE (no DELETE)
            .open(&held_path)
            .unwrap();
        assert!(fixture.save("held.txt").is_err());
        assert_eq!(fs::read_to_string(&held_path).unwrap(), "orig\n");
        assert_eq!(fixture.open("held.txt").unwrap().buffer.content, "edited\n");
        let reading = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(reader);
        });
        fixture.save("held.txt").unwrap();
        reading.join().unwrap();
        assert_eq!(fs::read_to_string(&held_path).unwrap(), "edited\n");

        let request = fixture.snapshot_request("held.txt", "again\n");
        let hold_alone = || {
            let mut options = fs::OpenOptions::new();
            options.read(true).share_mode(0).open(&held_path).unwrap()
        };
        let held = hold_alone();
        let refused = snapshot_buffer(&fixture.store, &fixture.workspace, request.clone());
        assert!(refused.is_err_and(|error| {
            error
                .public_message()
                .starts_with("Another program is using the file.")
        }));
        let let_go_soon = |held: fs::File| {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                drop(held);
            })
        };
        let holding = let_go_soon(held);
        snapshot_buffer(&fixture.store, &fixture.workspace, request).unwrap();
        holding.join().unwrap();
        let holding = let_go_soon(hold_alone());
        fixture.save("held.txt").unwrap();
        holding.join().unwrap();
        assert_eq!(fs::read_to_string(&held_path).unwrap(), "again\n");
        let locked = fs::File::open(&held_path).unwrap();
        locked.lock().unwrap();
        let holding = let_go_soon(locked);
        assert_eq!(fixture.open("held.txt").unwrap().buffer.content, "again\n");
        holding.join().unwrap();
        fixture.assert_no_temps();
    }
    assert_eq!(fs::read_to_string(outside_path).unwrap(), "unchanged");
}

#[test]
fn sqlite_revision_ordering_resurrection_and_dirty_buffer_cap_contracts() {
    let fixture = Fixture::new();
    let path = fixture.root.join("rev.txt");
    fs::write(&path, "disk\n").unwrap();

    // Newer snapshot wins; stale snapshot revision cannot overwrite it.
    let mut newer = fixture.snapshot_request("rev.txt", "v2\n");
    newer.revision = 2;
    let ack2 = snapshot_buffer(&fixture.store, &fixture.workspace, newer.clone()).unwrap();
    assert!(ack2.applied && ack2.dirty);

    let mut stale = newer.clone();
    stale.revision = 1;
    stale.content = "stale\n".into();
    let ack1 = snapshot_buffer(&fixture.store, &fixture.workspace, stale).unwrap();
    assert!(!ack1.applied);
    assert_eq!(fixture.open("rev.txt").unwrap().buffer.content, "v2\n");

    // After save (or discard), a delayed snapshot at the old revision cannot resurrect edits.
    fixture.save("rev.txt").unwrap();
    let delayed = snapshot_buffer(&fixture.store, &fixture.workspace, newer);
    assert!(delayed.is_err() || !delayed.unwrap().applied);
    assert!(!fixture.open("rev.txt").unwrap().dirty);

    // Partial/corrupt leftover temp file never alters the target on recovery.
    let partial_rel = ".rev.txt.sage-00000000-0000-0000-0000-000000000001.tmp";
    let partial = fixture.root.join(partial_rel);
    fs::write(&partial, b"\xff\xfe\x00partial").unwrap();
    let req = fixture.snapshot_request("rev.txt", "unsaved\n");
    snapshot_buffer(&fixture.store, &fixture.workspace, req).unwrap();
    fixture
        .store
        .set_editor_pending_temp(
            fixture.workspace.project_id(),
            &fixture.resource("rev.txt"),
            partial_rel,
        )
        .unwrap();
    recover_pending_saves(&fixture.store, &fixture.workspace).unwrap();
    let recovered = recovered_buffers(&fixture.store, fixture.workspace.project_id()).unwrap();
    assert_eq!(recovered.len(), 1);
    assert!(!partial.exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), "v2\n");
    discard_document(
        &fixture.store,
        &fixture.workspace,
        &fixture.resource("rev.txt"),
    )
    .unwrap();

    // Real SQLite dirty-buffer count cap refuses the N+1st dirty file.
    for i in 0..=sage_acp_store::MAX_DIRTY_BUFFERS {
        let name = format!("cap_{i}.txt");
        fs::write(fixture.root.join(&name), "a\n").unwrap();
        let req = fixture.snapshot_request(&name, "b\n");
        let res = snapshot_buffer(&fixture.store, &fixture.workspace, req);
        if i < sage_acp_store::MAX_DIRTY_BUFFERS {
            assert!(res.is_ok(), "dirty buffer {i} should succeed");
        } else {
            assert!(res.is_err(), "N+1st dirty buffer must be refused");
        }
    }
}
