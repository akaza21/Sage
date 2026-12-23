//! Black-box contract tests for durable device preferences and sidebar enrichment storage.
//!
//! Contracts locked in:
//! 1. OS hostname sanitization strips `.local`/`.lan`, normalizes ALL-CAPS single-word
//!    Windows NetBIOS names while preserving hyphen/digit hostnames, clamps to 64 chars,
//!    and returns `None` when blank.
//! 2. `SettingsStore` persists custom local device names and bounded remote devices across
//!    reopens and resets cleanly to the OS-detected name on `None`.
//! 3. `SettingsStore` persists all `SidebarEnrichment` metadata toggles plus Inbox
//!    `group_by`, `sort_by`, and `filter` preferences durably across reopens and
//!    upgrades legacy `sidebar_enrichment` tables additively without data loss.

use std::fs;
use std::path::PathBuf;

use sage_acp_core::sanitize_device_name;
use sage_workbench_store::{
    DeviceEntry, DeviceKind, PersistedBrowserTab, SettingsStore, SidebarEnrichment, UnsentWorkRow,
};
use uuid::Uuid;

fn temp_store_path(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("sage-store-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let db_path = dir.join("sage.db");
    (dir, db_path)
}

#[test]
fn device_name_sanitization_and_store_persistence_contract() {
    for (raw, expected) in [
        ("AKAZA", Some("Akaza")),
        ("akaza.local", Some("akaza")),
        ("DEV-01.lan", Some("DEV-01")),
        ("   ", None),
        ("MacBook-Pro.local", Some("MacBook-Pro")),
    ] {
        assert_eq!(
            sanitize_device_name(raw).as_deref(),
            expected,
            "raw={raw:?}"
        );
    }
    assert!(
        sanitize_device_name(&"a".repeat(200))
            .expect("clamped non-empty")
            .len()
            <= 64
    );

    let (dir, db_path) = temp_store_path("device-enrichment");
    let store = SettingsStore::open(&db_path).expect("open settings store");

    let initial = store
        .device_preferences()
        .expect("load initial device prefs");
    assert!(!initial.local_device_name.is_empty());
    assert!(!initial.custom_local_name);

    let renamed = store
        .set_local_device_name(Some("Akaza Studio"))
        .expect("rename local device");
    assert_eq!(renamed.local_device_name, "Akaza Studio");
    assert!(renamed.custom_local_name);

    let remote = DeviceEntry {
        id: "dev-vps".into(),
        name: "prod-vps".into(),
        kind: DeviceKind::Remote,
        address: Some("ssh://prod.example".into()),
        last_seen_ms: Some(1_700_000_000_000),
    };
    store
        .set_remote_devices(vec![remote])
        .expect("persist remote devices");

    let reloaded = SettingsStore::open(&db_path)
        .expect("reopen settings store")
        .device_preferences()
        .expect("reload device prefs");
    assert_eq!(reloaded.local_device_name, "Akaza Studio");
    assert!(reloaded.custom_local_name);
    assert_eq!(reloaded.remote_devices.len(), 1);
    assert_eq!(reloaded.remote_devices[0].name, "prod-vps");

    let reset = store
        .set_local_device_name(None)
        .expect("reset local device to OS name");
    assert_eq!(reset.local_device_name, reset.detected_os_name);
    assert!(!reset.custom_local_name);
    assert_eq!(reset.remote_devices.len(), 1);

    let custom_enrich = SidebarEnrichment {
        show_project: true,
        show_device: false,
        show_pr: true,
        show_harness: false,
        show_diff_stats: false,
        show_hover_overview: false,
    };
    store
        .set_sidebar_enrichment(custom_enrich)
        .expect("persist sidebar enrichment");
    assert_eq!(
        store.sidebar_inbox_prefs().expect("default inbox prefs"),
        (
            SidebarEnrichment::GROUP_STATUS,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_ALL,
            true,
        )
    );
    assert_eq!(
        store
            .update_sidebar_inbox_prefs(Some("invalid"), Some("invalid"), Some("invalid"), None)
            .expect("ignore invalid keys"),
        (
            SidebarEnrichment::GROUP_STATUS,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_ALL,
            true,
        )
    );
    let updated_prefs = store
        .update_sidebar_inbox_prefs(
            Some(SidebarEnrichment::GROUP_PROJECT),
            Some(SidebarEnrichment::SORT_CREATED),
            Some(SidebarEnrichment::FILTER_HAS_PR),
            Some(false),
        )
        .expect("persist inbox prefs");
    assert_eq!(
        updated_prefs,
        (
            SidebarEnrichment::GROUP_PROJECT,
            SidebarEnrichment::SORT_CREATED,
            SidebarEnrichment::FILTER_HAS_PR,
            false,
        )
    );
    assert!(SidebarEnrichment::is_non_default_inbox_view(
        updated_prefs.0,
        updated_prefs.1,
        updated_prefs.2,
    ));
    store
        .set_done_tray_height(212.0)
        .expect("persist done tray height");
    store
        .set_chat_done("chat-done-1", true)
        .expect("persist done chat");
    let reopened = SettingsStore::open(&db_path).expect("reopen settings store");
    let loaded_enrich = reopened
        .sidebar_enrichment()
        .expect("reload sidebar enrichment");
    assert_eq!(loaded_enrich, custom_enrich);
    assert_eq!(
        reopened.sidebar_inbox_prefs().expect("reload inbox prefs"),
        updated_prefs
    );
    assert!((reopened.done_tray_height().expect("reload tray height") - 212.0).abs() < 0.5);
    assert!(
        reopened
            .done_chat_ids()
            .expect("reload done chats")
            .contains("chat-done-1")
    );
    reopened
        .set_chat_done("chat-done-1", false)
        .expect("reopen done chat");
    assert!(
        !reopened
            .done_chat_ids()
            .expect("reload after reopen")
            .contains("chat-done-1")
    );

    // Y4/Y12: old-schema `browser_tabs` without `is_active` runs ALTER TABLE cleanly on reopen,
    // and `upsert_browser_tab` never clobbers the single-valued `is_active` marker.
    let legacy_db_path = dir.join("legacy-browser-tabs.db");
    {
        let raw = rusqlite::Connection::open(&legacy_db_path).expect("open legacy sqlite");
        raw.execute_batch(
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
             VALUES (1, 'proj-a', 'https://a.example/1', 'Legacy A', 0);",
        )
        .expect("seed old-schema browser_tabs");
    }
    let migrated = SettingsStore::open(&legacy_db_path).expect("migrate legacy browser_tabs");
    let loaded_legacy = migrated.load_browser_tabs().expect("load migrated tabs");
    assert_eq!(loaded_legacy.len(), 1);
    assert_eq!(loaded_legacy[0].id, 1);
    assert!(!loaded_legacy[0].is_active);
    assert!(
        migrated
            .upsert_browser_tab(&PersistedBrowserTab {
                id: 2,
                project_id: Some("proj-a".into()),
                url: Some("https://a.example/2".into()),
                title: Some("Tab B".into()),
                position: 1,
                is_active: false,
                pinned_app_id: Some("app-pin-2".into()),
            })
            .expect("upsert tab 2")
    );
    migrated
        .set_active_browser_tab(Some("proj-a"), Some(2))
        .expect("activate tab 2");
    // Upserting tab 2 with is_active: false must NOT clear its active marker (`Y4`).
    assert!(
        migrated
            .upsert_browser_tab(&PersistedBrowserTab {
                id: 2,
                project_id: Some("proj-a".into()),
                url: Some("https://a.example/2-updated".into()),
                title: Some("Tab B Updated".into()),
                position: 1,
                is_active: false,
                pinned_app_id: Some("app-pin-2".into()),
            })
            .expect("update tab 2")
    );
    assert!(
        migrated
            .upsert_browser_tab(&PersistedBrowserTab {
                id: 3,
                project_id: Some("proj-gone".into()),
                url: Some("https://gone.example/".into()),
                title: Some("Gone".into()),
                position: 0,
                is_active: false,
                pinned_app_id: None,
            })
            .expect("upsert gone tab")
    );
    assert_eq!(
        migrated
            .prune_browser_tabs_for_missing_projects(&["proj-a".into()])
            .expect("prune"),
        1
    );
    let reopened2 = SettingsStore::open(&legacy_db_path).expect("reopen migrated db");
    let after = reopened2.load_browser_tabs().expect("reload after prune");
    assert_eq!(after.len(), 2);
    assert!(
        after.iter().any(|t| t.id == 2 && t.is_active)
            && after.iter().all(|t| t.id == 2 || !t.is_active),
        "Y4: exactly tab 2 must remain active after upsert and reopen: {after:?}"
    );

    // BP-8: old-schema `browser_preferences` without `download_dir`/`ask_download` migrates
    // idempotently while preserving existing columns and round-tripping the new fields.
    let legacy_prefs_path = dir.join("legacy-browser-prefs.db");
    {
        let raw = rusqlite::Connection::open(&legacy_prefs_path).expect("open legacy prefs db");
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
        .expect("seed legacy browser_preferences");
    }
    let prefs_store = SettingsStore::open(&legacy_prefs_path).expect("migrate browser_preferences");
    {
        let raw = rusqlite::Connection::open(&legacy_prefs_path).unwrap();
        let leftover: i64 = raw
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('browser_developer_mode', 'browser_cdp_audit')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            leftover, 0,
            "P3-6: legacy developer-mode & audit tables must be dropped"
        );
    }
    let loaded_prefs = prefs_store
        .browser_preferences()
        .expect("read migrated prefs");
    assert!(loaded_prefs.show_full_url);
    assert_eq!(
        loaded_prefs.search_engine,
        sage_workbench_store::SearchEngine::Bing
    );
    assert_eq!(loaded_prefs.download_dir, None);
    assert!(!loaded_prefs.ask_download);
    let updated_prefs = prefs_store
        .set_browser_preferences(sage_workbench_store::BrowserPreferences {
            download_dir: Some(dir.display().to_string()),
            ask_download: true,
            ..loaded_prefs
        })
        .expect("save download prefs");
    let prefs_reopened = SettingsStore::open(&legacy_prefs_path).expect("reopen migrated prefs");
    assert_eq!(
        prefs_reopened.browser_preferences().expect("reload prefs"),
        updated_prefs
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wave47_history_dedupe_and_persisted_downloads_v4_contracts() {
    use sage_workbench_store::{HistoryDb, HistoryWrite, HistoryWriter, MAX_PERSISTED_DOWNLOADS};

    let dir = std::env::temp_dir().join(format!("sage-w47-hist-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("browsing-history.db");

    // Seed a realistic v3 database (visits + favicons, no browser_downloads table) and verify v3 -> v4 migration.
    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.execute_batch(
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
             VALUES ('https://example.org/old', 'Old Visit', 1699999000000);
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }

    let path_str = db_path.to_str().unwrap();
    let mut db = HistoryDb::open(path_str).expect("v3 -> v4 migration succeeds");
    let mut writer = HistoryWriter::default();

    // P3-5: per-tab dedupe collapses same-tab adjacent repeats within 60 s, keeps >60 s,
    // keeps distinct tabs, keeps A->B->A revisits, and preserves pre-migration visits.
    let base_ts = 1_700_000_000_000_i64;
    let url = "https://httpbin.org/anything?q=a%3B%20b";
    let url_b = "https://httpbin.org/other";
    db.apply(
        &mut writer,
        &[
            HistoryWrite::Visit {
                tab: "t1".into(),
                url: url.into(),
                title: Some("First".into()),
                visited_at: base_ts,
                same_document: false,
            },
            HistoryWrite::Visit {
                tab: "t1".into(),
                url: url.into(),
                title: Some("Updated".into()),
                visited_at: base_ts + 5_000,
                same_document: false,
            },
            HistoryWrite::Visit {
                tab: "t2".into(),
                url: url.into(),
                title: Some("Tab 2".into()),
                visited_at: base_ts + 6_000,
                same_document: false,
            },
            HistoryWrite::Visit {
                tab: "t1".into(),
                url: url_b.into(),
                title: Some("B".into()),
                visited_at: base_ts + 7_000,
                same_document: false,
            },
            HistoryWrite::Visit {
                tab: "t1".into(),
                url: url.into(),
                title: Some("Revisit".into()),
                visited_at: base_ts + 8_000,
                same_document: false,
            },
            HistoryWrite::Visit {
                tab: "t1".into(),
                url: url.into(),
                title: Some("After 60s".into()),
                visited_at: base_ts + 75_000,
                same_document: false,
            },
        ],
        base_ts + 75_000,
    )
    .unwrap();
    let page = db.page("", None, 20).unwrap();
    assert!(
        page.visits
            .iter()
            .any(|v| v.url == "https://example.org/old" && v.title.as_deref() == Some("Old Visit")),
        "pre-migration v3 visit must survive v3 -> v4 migration"
    );
    let matches: Vec<_> = page.visits.iter().filter(|v| v.url == url).collect();
    assert_eq!(
        matches.len(),
        4,
        "P3-5: t1 collapsed (1) + t2 separate (1) + t1 A->B->A revisit (1) + t1 >60s (1) = 4"
    );
    assert_eq!(matches[0].title.as_deref(), Some("After 60s"));
    assert_eq!(matches[3].title.as_deref(), Some("Updated"));

    // P3-8: invalid download rows return Err instead of silent Ok(0).
    assert!(
        db.record_download(
            "",
            "https://example.com",
            "C:\\Downloads\\x.txt",
            1,
            false,
            base_ts
        )
        .is_err()
    );
    assert!(
        db.record_download("x.txt", "https://example.com", "", 1, false, base_ts)
            .is_err()
    );

    // S3/KK14 + P3-7: persisted downloads survive reopen, cap at 100, and delete by row id
    // (deleting one of two same-path rows keeps the sibling row intact).
    for i in 0..(MAX_PERSISTED_DOWNLOADS + 10) {
        db.record_download(
            &format!("file-{i}.txt"),
            "https://example.com",
            &format!("C:\\Downloads\\file-{i}.txt"),
            128 + i as u64,
            false,
            base_ts + i as i64,
        )
        .unwrap();
    }
    let dup1 = db
        .record_download(
            "dup.pdf",
            "https://example.com",
            "C:\\Downloads\\dup.pdf",
            512,
            false,
            base_ts + 200,
        )
        .unwrap();
    let dup2 = db
        .record_download(
            "dup.pdf",
            "https://example.com",
            "C:\\Downloads\\dup.pdf",
            512,
            false,
            base_ts + 201,
        )
        .unwrap();
    drop(db);
    let reopened = HistoryDb::open(path_str).expect("reopen v4 db");
    let rows = reopened.list_downloads().unwrap();
    assert_eq!(rows.len(), MAX_PERSISTED_DOWNLOADS);
    assert_eq!(rows[0].id, dup2);
    assert_eq!(rows[1].id, dup1);
    assert_eq!(reopened.remove_download_by_id(dup2).unwrap(), 1);
    let after_rm = reopened.list_downloads().unwrap();
    assert_eq!(after_rm.len(), MAX_PERSISTED_DOWNLOADS - 1);
    assert_eq!(
        after_rm[0].id, dup1,
        "P3-7: removing by id must leave sibling download with identical path intact"
    );
    assert_eq!(
        reopened.clear_downloads().unwrap(),
        MAX_PERSISTED_DOWNLOADS - 1
    );
    assert!(reopened.list_downloads().unwrap().is_empty());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unsent_work_keeps_typed_text_when_attachments_fill_the_space() {
    let (dir, db_path) = temp_store_path("unsent");
    let store = SettingsStore::open(&db_path).expect("open settings");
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
        .expect("save");
    assert_eq!(too_large, [("chat".to_owned(), "extras-2".to_owned())]);
    store
        .save_unsent_work([row("queued", None)])
        .expect("remove");
    drop(store);

    let reopened = SettingsStore::open(&db_path).expect("reopen settings");
    let kept: Vec<_> = reopened
        .unsent_work()
        .expect("read")
        .into_iter()
        .map(|row| row.part)
        .collect();
    assert_eq!(kept, ["extras-1", "text"]);
    drop(reopened);
    let _ = fs::remove_dir_all(dir);
}
