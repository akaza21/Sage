use super::*;

fn inotify_record(wd: i32, mask: u32, name: &str) -> Vec<u8> {
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.push(0);
    while !name_bytes.len().is_multiple_of(4) {
        name_bytes.push(0);
    }
    let mut bytes = vec![0_u8; INOTIFY_EVENT_BYTES];
    bytes[0..4].copy_from_slice(&wd.to_le_bytes());
    bytes[4..8].copy_from_slice(&mask.to_le_bytes());
    bytes[12..16].copy_from_slice(&(name_bytes.len() as u32).to_le_bytes());
    bytes.extend(name_bytes);
    bytes
}

#[test]
fn inotify_delivery_joins_folders_normalizes_and_resyncs_on_overflow_or_tree_change() {
    let overflow = (OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
    assert_eq!(
        unix_watch_delivery(None, UnixWatchKind::Changed).unwrap(),
        overflow
    );
    assert_eq!(
        unix_watch_delivery(Some("src\\a.ts"), UnixWatchKind::Created).unwrap(),
        ("src/a.ts".into(), 1)
    );
    assert_eq!(
        unix_watch_delivery(Some("../escape"), UnixWatchKind::Created)
            .unwrap_err()
            .code(),
        "schema-invalid"
    );

    let mut folders = InotifyFolders::new(true);
    folders.record(1, Some(String::new()));
    folders.record(2, Some("src".into()));

    let mut buf = inotify_record(1, IN_CREATE, "main.ts");
    buf.extend(inotify_record(2, IN_MODIFY, "lib.ts"));
    buf.extend(inotify_record(-1, IN_Q_OVERFLOW, ""));
    assert_eq!(
        unix_watch_deliveries_from_inotify_bytes(&buf, &folders),
        InotifyBatch {
            deliveries: vec![
                ("main.ts".into(), 1),
                ("src/lib.ts".into(), 3),
                overflow.clone()
            ],
            created_dirs: Vec::new(),
            removed_dirs: Vec::new(),
            rewatch: true,
        }
    );

    let dir_del = inotify_record(1, IN_ISDIR | IN_DELETE, "src");
    assert_eq!(
        unix_watch_deliveries_from_inotify_bytes(&dir_del, &folders),
        InotifyBatch {
            deliveries: vec![("src".into(), 2)],
            created_dirs: Vec::new(),
            removed_dirs: vec!["src".into()],
            rewatch: false,
        }
    );

    let dir_add = inotify_record(1, IN_ISDIR | IN_CREATE, "pkg");
    assert_eq!(
        unix_watch_deliveries_from_inotify_bytes(&dir_add, &folders),
        InotifyBatch {
            deliveries: vec![("pkg".into(), 1)],
            created_dirs: vec!["pkg".into()],
            removed_dirs: Vec::new(),
            rewatch: false,
        }
    );
}

#[test]
fn bounded_watch_directories_enforce_caps_and_skip_ignored_dirs() {
    let root = sage_test_support::temp_dir::TestTempDir::new("sage-unix-watch");
    for name in ["src", ".git", "node_modules", "target"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let (dirs, truncated) = bounded_watch_directories(&root, skip_checkout_folder).unwrap();
    assert!(!truncated);
    let mut below_root: Vec<_> = dirs[1..]
        .iter()
        .filter_map(|path| path.file_name().and_then(|s| s.to_str()))
        .collect();
    below_root.sort();
    assert_eq!(below_root, ["src", "target"]);

    let (capped, hit_cap) =
        bounded_watch_directories_within(&root, skip_checkout_folder, 2, 1).unwrap();
    assert!(hit_cap && capped.len() == 1);
}

#[test]
fn inotify_bytes_touched_watch_file_detects_exclude_edits_and_ignores_unrelated_events() {
    let unrelated = inotify_record(9, IN_MODIFY, "refs");
    assert!(!inotify_bytes_touched_watch_file(&unrelated, 9, b"exclude"));
    let other_wd = inotify_record(4, IN_MODIFY, "exclude");
    assert!(!inotify_bytes_touched_watch_file(&other_wd, 9, b"exclude"));
    let touched = inotify_record(9, IN_MOVED_TO, "exclude");
    assert!(inotify_bytes_touched_watch_file(&touched, 9, b"exclude"));
    let deleted_dir = inotify_record(9, IN_DELETE_SELF, "");
    assert!(inotify_bytes_touched_watch_file(
        &deleted_dir,
        9,
        b"exclude"
    ));
}
