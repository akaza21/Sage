use sage_acp_core::sanitize_device_name;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    BrowserPreferences, DeviceEntry, DeviceKind, HistoryDb, HistoryWrite, HistoryWriter,
    MAX_PERSISTED_DOWNLOADS, PersistedBrowserTab, SearchEngine, SettingsStore, SidebarEnrichment,
    UnsentWorkRow,
};

#[test]
fn device_names_are_cleaned_and_the_chosen_name_survives_a_restart() {
    for (raw, expected) in [
        ("AKAZA", Some("Akaza")),
        ("akaza.local", Some("akaza")),
        ("DEV-01.lan", Some("DEV-01")),
        ("   ", None),
    ] {
        assert_eq!(sanitize_device_name(raw).as_deref(), expected, "{raw:?}");
    }

    let dir = TestTempDir::new("sage-device");
    let path = dir.join("sage.db");
    let store = SettingsStore::open(&path).unwrap();
    assert!(!store.device_preferences().unwrap().custom_local_name);
    store.set_local_device_name(Some("Akaza Studio")).unwrap();
    let remote = DeviceEntry {
        id: "dev-vps".into(),
        name: "prod-vps".into(),
        kind: DeviceKind::Remote,
        address: Some("ssh://prod.example".into()),
        last_seen_ms: Some(1_700_000_000_000),
    };
    store.set_remote_devices(vec![remote]).unwrap();
    drop(store);

    let store = SettingsStore::open(&path).unwrap();
    let saved = store.device_preferences().unwrap();
    assert_eq!(saved.local_device_name, "Akaza Studio");
    assert!(saved.custom_local_name);
    assert_eq!(saved.remote_devices[0].name, "prod-vps");
    let reset = store.set_local_device_name(None).unwrap();
    assert_eq!(reset.local_device_name, reset.detected_os_name);
    assert_eq!(reset.remote_devices.len(), 1);
}

#[test]
fn sidebar_choices_and_done_chats_survive_a_restart() {
    let dir = TestTempDir::new("sage-sidebar");
    let path = dir.join("sage.db");
    let store = SettingsStore::open(&path).unwrap();
    let shown = SidebarEnrichment {
        show_project: true,
        show_device: false,
        show_pr: true,
        show_harness: false,
        show_diff_stats: false,
        show_hover_overview: false,
    };
    store.set_sidebar_enrichment(shown).unwrap();
    let defaults = store.sidebar_inbox_prefs().unwrap();
    assert_eq!(
        store
            .update_sidebar_inbox_prefs(Some("invalid"), Some("invalid"), Some("invalid"), None)
            .unwrap(),
        defaults
    );
    let chosen = (
        SidebarEnrichment::GROUP_PROJECT,
        SidebarEnrichment::SORT_CREATED,
        SidebarEnrichment::FILTER_HAS_PR,
        false,
    );
    store
        .update_sidebar_inbox_prefs(Some(chosen.0), Some(chosen.1), Some(chosen.2), Some(false))
        .unwrap();
    store.set_chat_done("done", true).unwrap();
    store.set_chat_done("reopened", true).unwrap();
    store.set_chat_done("reopened", false).unwrap();
    drop(store);

    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.sidebar_enrichment().unwrap(), shown);
    assert_eq!(store.sidebar_inbox_prefs().unwrap(), chosen);
    let done = store.done_chat_ids().unwrap();
    assert!(done.contains("done") && !done.contains("reopened"));
}

#[test]
fn legacy_browser_tabs_are_kept_and_saving_a_tab_never_moves_the_active_mark() {
    let dir = TestTempDir::new("sage-browser-tabs");
    let path = dir.join("sage.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE browser_tabs (
               id INTEGER PRIMARY KEY CHECK (id >= 1),
               project_id TEXT NOT NULL DEFAULT '',
               url TEXT,
               title TEXT,
               history_json TEXT NOT NULL DEFAULT '[]',
               history_cursor INTEGER,
               position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0)
             ) STRICT;
             INSERT INTO browser_tabs (id, project_id, url, title, position)
             VALUES (1, 'kept', 'https://a.example/1', 'Legacy', 0);",
        )
        .unwrap();
    let store = SettingsStore::open(&path).unwrap();
    let save = |id: u64, project: &str, title: &str| {
        let tab = PersistedBrowserTab {
            id,
            project_id: Some(project.into()),
            chat_id: None,
            url: Some(format!("https://a.example/{id}")),
            title: Some(title.into()),
            position: 1,
            is_active: false,
            pinned_app_id: None,
        };
        assert!(store.upsert_browser_tab(&tab).unwrap(), "tab {id}");
    };
    save(2, "kept", "Active");
    store
        .set_active_browser_tab(Some("kept"), None, Some(2))
        .unwrap();
    save(2, "kept", "Updated");
    save(3, "gone", "Gone");
    let pruned = store.prune_browser_tabs_for_missing_projects(&["kept".into()]);
    assert_eq!(pruned.unwrap(), 1);
    drop(store);

    let store = SettingsStore::open(&path).unwrap();
    let mut tabs = store.load_browser_tabs().unwrap();
    tabs.sort_by_key(|tab| tab.id);
    let tabs: Vec<_> = tabs
        .iter()
        .map(|tab| (tab.id, tab.title.as_deref(), tab.is_active))
        .collect();
    assert_eq!(
        tabs,
        [(1, Some("Legacy"), false), (2, Some("Updated"), true)]
    );
}

#[test]
fn legacy_browser_preferences_are_kept_and_the_developer_tables_dropped() {
    let dir = TestTempDir::new("sage-browser-preferences");
    let path = dir.join("sage.db");
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TABLE browser_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_full_url INTEGER NOT NULL CHECK (show_full_url IN (0, 1)),
           search_engine TEXT NOT NULL DEFAULT 'google'
         ) STRICT;
         INSERT INTO browser_preferences (singleton, show_full_url, search_engine)
         VALUES (1, 1, 'bing');
         CREATE TABLE browser_developer_mode (id INTEGER PRIMARY KEY) STRICT;
         CREATE TABLE browser_cdp_audit (id INTEGER PRIMARY KEY) STRICT;",
    )
    .unwrap();
    let store = SettingsStore::open(&path).unwrap();
    let leftover: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE name IN ('browser_developer_mode', 'browser_cdp_audit')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftover, 0);
    let migrated = store.browser_preferences().unwrap();
    assert!(migrated.show_full_url && !migrated.ask_download);
    assert_eq!(migrated.search_engine, SearchEngine::Bing);
    assert_eq!(migrated.download_dir, None);
    let updated = store
        .set_browser_preferences(BrowserPreferences {
            download_dir: Some(dir.display().to_string()),
            ask_download: true,
            ..migrated
        })
        .unwrap();
    let reopened = SettingsStore::open(&path).unwrap();
    assert_eq!(reopened.browser_preferences().unwrap(), updated);
}

#[test]
fn history_of_version_3_is_kept_and_quick_repeats_in_one_tab_are_one_visit() {
    let dir = TestTempDir::new("sage-history");
    let path = dir.join("browsing-history.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE browser_visits (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               url TEXT NOT NULL CHECK (length(url) BETWEEN 1 AND 2048),
               title TEXT CHECK (title IS NULL OR length(title) BETWEEN 1 AND 256),
               visited_at INTEGER NOT NULL CHECK (visited_at >= 0)
             ) STRICT;
             CREATE INDEX browser_visits_by_time ON browser_visits(visited_at);
             CREATE INDEX browser_visits_by_url ON browser_visits(url);
             CREATE TABLE origin_favicons (
               origin TEXT PRIMARY KEY CHECK (length(origin) BETWEEN 1 AND 512),
               png BLOB NOT NULL CHECK (length(png) BETWEEN 45 AND 32768),
               updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
             ) STRICT;
             INSERT INTO browser_visits (url, title, visited_at)
             VALUES ('https://example.org/old', 'Old visit', 1699999000000);
             PRAGMA user_version = 3;",
        )
        .unwrap();
    let mut db = HistoryDb::open(path.to_str().unwrap()).unwrap();
    let start = 1_700_000_000_000;
    let visits = [
        ("t1", "a", "First", 0),
        ("t1", "a", "Repeated", 5_000),
        ("t2", "a", "Other tab", 6_000),
        ("t1", "b", "Other page", 7_000),
        ("t1", "a", "Revisit", 8_000),
        ("t1", "a", "After a minute", 75_000),
    ]
    .map(|(tab, page, title, after)| HistoryWrite::Visit {
        tab: tab.into(),
        url: format!("https://example.com/{page}"),
        title: Some(title.into()),
        visited_at: start + after,
        same_document: false,
    });
    db.apply(&mut HistoryWriter::default(), &visits, start + 75_000)
        .unwrap();
    let page = db.page("", None, 20).unwrap();
    let titles: Vec<_> = page
        .visits
        .iter()
        .filter_map(|visit| visit.title.as_deref())
        .collect();
    assert_eq!(
        titles,
        [
            "After a minute",
            "Revisit",
            "Other page",
            "Other tab",
            "Repeated",
            "Old visit"
        ]
    );
}

#[test]
fn downloads_survive_a_restart_stay_bounded_and_are_removed_one_by_one() {
    let dir = TestTempDir::new("sage-downloads");
    let path = dir.join("browsing-history.db");
    let path = path.to_str().unwrap();
    let mut db = HistoryDb::open(path).unwrap();
    let mut record = |name: &str, target: &str, at: i64| {
        db.record_download(name, "https://example.com", target, 1, false, at)
    };
    assert!(record("", "C:\\Downloads\\x.txt", 1).is_err());
    assert!(record("x.txt", "", 1).is_err());
    for at in 1..=MAX_PERSISTED_DOWNLOADS as i64 {
        record("old.txt", "C:\\Downloads\\old.txt", at).unwrap();
    }
    let first = record("same.pdf", "C:\\Downloads\\same.pdf", 1_000).unwrap();
    let second = record("same.pdf", "C:\\Downloads\\same.pdf", 1_001).unwrap();
    drop(db);

    let db = HistoryDb::open(path).unwrap();
    let rows = db.list_downloads().unwrap();
    assert_eq!(rows.len(), MAX_PERSISTED_DOWNLOADS);
    assert_eq!([rows[0].id, rows[1].id], [second, first]);
    assert_eq!(db.remove_download_by_id(second).unwrap(), 1);
    let rows = db.list_downloads().unwrap();
    assert_eq!(rows[0].id, first, "the row with the same path stays");
    assert_eq!(db.clear_downloads().unwrap(), rows.len());
    assert!(db.list_downloads().unwrap().is_empty());
}

#[test]
fn unsent_work_keeps_typed_text_when_attachments_fill_the_space() {
    let dir = TestTempDir::new("sage-unsent");
    let path = dir.join("sage.db");
    let store = SettingsStore::open(&path).unwrap();
    let row = |part: &str, body: Option<String>| UnsentWorkRow {
        chat_id: "chat".to_owned(),
        part: part.to_owned(),
        body,
    };
    let attachment = || Some("a".repeat(40 * 1024 * 1024));
    let too_large = store
        .save_unsent_work([
            row("extras-1", attachment()),
            row("extras-2", attachment()),
            row("text", Some("half a thought".to_owned())),
            row("queued", Some("later".to_owned())),
        ])
        .unwrap();
    assert_eq!(too_large, [("chat".to_owned(), "extras-2".to_owned())]);
    store.save_unsent_work([row("queued", None)]).unwrap();
    drop(store);

    let kept = SettingsStore::open(&path).unwrap().unsent_work().unwrap();
    let kept: Vec<_> = kept.iter().map(|row| row.part.as_str()).collect();
    assert_eq!(kept, ["extras-1", "text"]);
}
