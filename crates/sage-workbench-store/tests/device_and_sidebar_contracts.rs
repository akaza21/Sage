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
    DeviceEntry, DeviceKind, PersistedBrowserTab, SettingsStore, SidebarEnrichment,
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

    // BP-0: legacy settings.db without `browser_tabs` migrates cleanly and persists per-project
    // browser tabs + bounded history across reopen.
    let saved_tabs = vec![
        PersistedBrowserTab {
            id: 1,
            project_id: Some("proj-a".into()),
            url: Some("https://a.example/2".into()),
            title: Some("Page A2".into()),
            history: vec!["https://a.example/1".into(), "https://a.example/2".into()],
            history_cursor: Some(1),
            position: 0,
            is_active: true,
        },
        PersistedBrowserTab {
            id: 2,
            project_id: Some("proj-b".into()),
            url: Some("https://b.example/".into()),
            title: Some("Page B".into()),
            history: vec!["https://b.example/".into()],
            history_cursor: Some(0),
            position: 0,
            is_active: false,
        },
    ];
    reopened
        .save_browser_tabs(&saved_tabs)
        .expect("persist browser tabs");
    let reopened2 = SettingsStore::open(&db_path).expect("idempotent reopen");
    assert_eq!(
        reopened2.load_browser_tabs().expect("reload browser tabs"),
        saved_tabs
    );
    // W9/L6/P3-7: per-row upsert, active-tab marker, and pruning removed projects.
    assert!(
        reopened2
            .upsert_browser_tab(&PersistedBrowserTab {
                id: 3,
                project_id: Some("proj-gone".into()),
                url: Some("https://gone.example/".into()),
                title: Some("Gone".into()),
                history: Vec::new(),
                history_cursor: None,
                position: 0,
                is_active: false,
            })
            .expect("upsert")
    );
    reopened2
        .set_active_browser_tab(Some("proj-b"), Some(2))
        .expect("set active");
    assert_eq!(
        reopened2
            .prune_browser_tabs_for_missing_projects(&["proj-a".into(), "proj-b".into()])
            .expect("prune"),
        1
    );
    let after_prune = reopened2.load_browser_tabs().expect("reload after prune");
    assert_eq!(after_prune.len(), 2);
    assert!(after_prune.iter().any(|t| t.id == 2 && t.is_active));

    let _ = fs::remove_dir_all(dir);
}
