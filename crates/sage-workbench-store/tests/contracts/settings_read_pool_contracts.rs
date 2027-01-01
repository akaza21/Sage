use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use rusqlite::Connection;
use sage_acp_store::open_migrated_database;
use sage_db::{database::DatabaseOptions, physical_storage::StorageLimits};
use sage_domain::editor::{BufferSnapshotRequest, DocumentVersion, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_project::conservative_overlap_key;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    EditorBufferStore, EditorValue, ProjectCreateStore, ProjectRegistryStore, SettingsStore,
    default_editor_settings,
};
use serde_json::json;

#[test]
fn read_pool_serves_reads_during_write_and_checkpoint_truncates_wal() {
    let mem = SettingsStore::open(Path::new(":memory:")).unwrap();
    assert_eq!(mem.pooled_reader_available_count(), 0);

    let dir = TestTempDir::new("sage-settings-pool");
    let path = dir.path().join("settings.db");
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.pooled_reader_available_count(), 2);

    store
        .set_editor_settings(&BTreeMap::from([("editor.tabSize".into(), json!(4))]))
        .unwrap();
    store
        .set_project_editor_setting("proj-1", "files.autoSave", Some(&json!("afterDelay")))
        .unwrap();
    store
        .set_keyboard_shortcuts(&BTreeMap::from([("cmd.a".into(), "ctrl-k".into())]))
        .unwrap();

    // Hold SQLite's write lock on `writer` while a background write on `store` holds its
    // Rust write mutex waiting on SQLite; pooled readers must still serve reads immediately
    // instead of deadlocking on `store`'s write mutex.
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let started_bg = Arc::clone(&started);
    let store_bg = store.clone();
    let bg_write = std::thread::spawn(move || {
        started_bg.store(true, Ordering::Release);
        store_bg.set_editor_settings(&BTreeMap::from([("editor.wordWrap".into(), json!(false))]))
    });
    while !started.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        store.editor_settings().unwrap().get("editor.tabSize"),
        Some(&EditorValue::Int(4))
    );
    assert_eq!(
        store
            .editor_settings_in("proj-1")
            .unwrap()
            .get("files.autoSave"),
        Some(&EditorValue::Text("afterDelay"))
    );
    assert_eq!(
        store.keyboard_shortcuts().unwrap().get("cmd.a"),
        Some(&"ctrl-k".to_owned())
    );
    let (_, _, (user, proj_map, ..), _) = store.startup_snapshot().unwrap();
    assert_eq!(user.get("editor.tabSize"), Some(&EditorValue::Int(4)));
    assert_eq!(
        proj_map.get("proj-1").and_then(|m| m.get("files.autoSave")),
        Some(&EditorValue::Text("afterDelay"))
    );
    writer.execute_batch("COMMIT;").unwrap();
    drop(writer);
    bg_write.join().unwrap().unwrap();

    store.checkpoint_and_close().unwrap();
    assert_eq!(store.pooled_reader_available_count(), 0);
    let wal = dir.path().join("settings.db-wal");
    assert!(wal.metadata().map_or(true, |m| m.len() == 0));
    assert_eq!(
        store.editor_settings().unwrap().get("editor.tabSize"),
        Some(&EditorValue::Int(4))
    );
}

#[test]
fn folder_lookup_and_unsaved_buffer_queries_match_database_state() {
    let dir = TestTempDir::new("sage-folder-lookup");
    let root_one = dir.path().join("repo-one");
    let root_two = dir.path().join("repo-two");
    std::fs::create_dir_all(&root_one).unwrap();
    std::fs::create_dir_all(&root_two).unwrap();
    let db = open_migrated_database(
        &dir.path().join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let settings = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
    let project = db.create_project_from_root(&root_one).unwrap();
    let root_id = project.roots[0].id.clone();

    let canonical_one = conservative_overlap_key(&root_one.canonicalize().unwrap());
    assert_eq!(
        settings.project_of_folder_key(&db, &canonical_one).unwrap(),
        Some(project.id.clone())
    );
    assert_eq!(
        settings
            .project_of_folder_key(&db, &conservative_overlap_key(&root_two))
            .unwrap(),
        None
    );

    assert!(
        settings
            .projects_with_unsaved_editor_buffers(&db)
            .unwrap()
            .is_empty()
    );
    let resource = ResourceRef {
        root_id,
        relative_path: "main.rs".into(),
    };
    let req = BufferSnapshotRequest {
        resource: resource.clone(),
        base: DocumentVersion {
            fingerprint: "base".into(),
            byte_len: 0,
            modified_at: None,
        },
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "hello".into(),
        revision: 1,
    };
    db.persist_editor_buffer(&project.id, &req, "hello", "buf")
        .unwrap();
    assert_eq!(
        settings.projects_with_unsaved_editor_buffers(&db).unwrap(),
        vec![project.id.clone()]
    );
    db.delete_editor_buffer(&project.id, &resource).unwrap();
    assert!(
        settings
            .projects_with_unsaved_editor_buffers(&db)
            .unwrap()
            .is_empty()
    );

    db.add_project_root(&project.id, &root_two).unwrap();
    assert_eq!(
        settings.project_of_folder_key(&db, &canonical_one).unwrap(),
        None
    );
}

#[test]
fn schema_version_gate_upgrades_once_and_strips_dead_multicursor_key() {
    let dir = TestTempDir::new("sage-settings-schema");
    let path = dir.path().join("settings.db");
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TABLE editor_appearance (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           font_size INTEGER NOT NULL,
           tab_size INTEGER NOT NULL,
           word_wrap INTEGER NOT NULL
         ) STRICT;
         INSERT INTO editor_appearance VALUES (1, 14, 4, 1);
         CREATE TABLE editor_settings (
           key TEXT PRIMARY KEY,
           value TEXT NOT NULL,
           version INTEGER NOT NULL
         ) STRICT;
         INSERT INTO editor_settings VALUES ('editor.multiCursorModifier', '\"alt\"', 1);
         CREATE TABLE project_editor_settings (
           project_id TEXT NOT NULL,
           key TEXT NOT NULL,
           value TEXT NOT NULL,
           PRIMARY KEY (project_id, key)
         ) STRICT, WITHOUT ROWID;
         INSERT INTO project_editor_settings VALUES ('p1', 'editor.multiCursorModifier', '\"alt\"');",
    )
    .unwrap();
    drop(raw);

    let store = SettingsStore::open(&path).unwrap();
    assert!(store.migrated_on_open());
    let version: i64 = Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2);
    assert!(!default_editor_settings().contains_key("editor.multiCursorModifier"));
    assert_eq!(
        store
            .admit_editor_setting("editor.multiCursorModifier", &json!("ctrlCmd"))
            .unwrap(),
        None
    );
    assert_eq!(
        store.editor_settings().unwrap().get("editor.tabSize"),
        Some(&EditorValue::Int(4))
    );
    drop(store);

    let check = Connection::open(&path).unwrap();
    let user_left: i64 = check
        .query_row(
            "SELECT COUNT(*) FROM editor_settings WHERE key = 'editor.multiCursorModifier'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let proj_left: i64 = check
        .query_row(
            "SELECT COUNT(*) FROM project_editor_settings WHERE key = 'editor.multiCursorModifier'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((user_left, proj_left), (0, 0));
    drop(check);

    // Reopening with current user_version skips re-migration fast-path and preserves values.
    let reopened = SettingsStore::open(&path).unwrap();
    assert!(!reopened.migrated_on_open());
    assert_eq!(
        reopened.editor_settings().unwrap().get("editor.tabSize"),
        Some(&EditorValue::Int(4))
    );
}
