use std::path::Path;

use rusqlite::Connection;
use sage_domain::chat::{WorkbenchLayout, WorkbenchWindowMode};
use sage_test_support::TestTempDir;
use sage_workbench_store::SettingsStore;

const OLD_WRITE: &str = "INSERT INTO workbench_layout
    (singleton, editor_tool_rail_width, window_mode, agent_sidebar_width,
     agent_pane_open, agent_pane_maximized)
  VALUES (1, 300, 'editor', 320, 1, 1)
  ON CONFLICT(singleton) DO UPDATE SET
    editor_tool_rail_width=excluded.editor_tool_rail_width, window_mode=excluded.window_mode,
    agent_sidebar_width=excluded.agent_sidebar_width, agent_pane_open=excluded.agent_pane_open,
    agent_pane_maximized=excluded.agent_pane_maximized";

fn seed_two_level_profile(path: &Path) {
    let old = Connection::open(path).unwrap();
    old.execute_batch(
        "CREATE TABLE workbench_layout (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           editor_tool_rail_width INTEGER NOT NULL
             CHECK (editor_tool_rail_width BETWEEN 200 AND 420),
           window_mode TEXT NOT NULL CHECK (window_mode IN ('agent', 'editor')),
           agent_sidebar_width INTEGER
             CHECK (agent_sidebar_width IS NULL OR agent_sidebar_width BETWEEN 256 AND 456),
           agent_pane_open INTEGER NOT NULL DEFAULT 0 CHECK (agent_pane_open IN (0, 1)),
           agent_pane_maximized INTEGER NOT NULL DEFAULT 0
             CHECK (agent_pane_maximized IN (0, 1))
         ) STRICT;",
    )
    .unwrap();
    old.execute(OLD_WRITE, []).unwrap();
}

#[test]
fn two_level_profile_upgrades_behind_a_backup_and_still_opens_in_the_old_app() {
    let dir = TestTempDir::new("sage-window-level");
    let path = dir.path().join("settings.db");
    seed_two_level_profile(&path);
    let saved = WorkbenchLayout {
        editor_tool_rail_width: 300.0,
        window_mode: WorkbenchWindowMode::Editor,
        agent_sidebar_width: Some(320.0),
        agent_pane_open: true,
        agent_pane_maximized: true,
        agent_pane_width: None,
        agent_overview_percent: None,
        editor_panel_height: None,
    };
    let surface = WorkbenchLayout {
        window_mode: WorkbenchWindowMode::Surface,
        agent_pane_width: Some(640.0),
        agent_overview_percent: Some(35.0),
        editor_panel_height: Some(410.0),
        ..saved
    };

    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.workbench_layout().unwrap(), Some(saved));
    store.set_workbench_layout(surface).unwrap();
    drop(store);
    let mode = |path: &Path| -> String {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT window_mode FROM workbench_layout", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let backup = dir.path().join("settings.db.pre-surface-level.bak");
    assert_eq!(mode(&backup), "editor");

    let reopened = SettingsStore::open(&path).unwrap();
    assert_eq!(reopened.workbench_layout().unwrap(), Some(surface));
    drop(reopened);

    Connection::open(&path)
        .unwrap()
        .execute(OLD_WRITE, [])
        .unwrap();
    let upgraded_again = SettingsStore::open(&path).unwrap();
    assert_eq!(
        upgraded_again.workbench_layout().unwrap(),
        Some(WorkbenchLayout {
            agent_pane_width: surface.agent_pane_width,
            agent_overview_percent: surface.agent_overview_percent,
            editor_panel_height: surface.editor_panel_height,
            ..saved
        })
    );
}

#[test]
fn failed_backup_leaves_the_profile_alone_and_upgrades_on_the_next_start() {
    let dir = TestTempDir::new("sage-window-level-backup");
    let path = dir.path().join("settings.db");
    seed_two_level_profile(&path);
    let blocked = dir.path().join("settings.db.pre-surface-level.bak.partial");
    std::fs::create_dir(&blocked).unwrap();

    let store = SettingsStore::open(&path).unwrap();
    let saved = store.workbench_layout().unwrap().unwrap();
    assert_eq!(saved.window_mode, WorkbenchWindowMode::Editor);
    let surface = WorkbenchLayout {
        window_mode: WorkbenchWindowMode::Surface,
        ..saved
    };
    assert!(store.set_workbench_layout(surface).is_err());
    drop(store);

    std::fs::remove_dir(&blocked).unwrap();
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.workbench_layout().unwrap(), Some(saved));
    store.set_workbench_layout(surface).unwrap();
    assert_eq!(store.workbench_layout().unwrap(), Some(surface));
}

#[test]
fn legacy_files_right_pane_tab_drops_cleanly_without_wiping_sibling_tabs() {
    use sage_workbench_store::{RightPaneTab, RightPaneTabs};

    let dir = TestTempDir::new("sage-legacy-files-tab");
    let path = dir.path().join("settings.db");
    let store = SettingsStore::open(&path).unwrap();
    drop(store);

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO right_pane_tabs(chat_id, open_json, shown) VALUES(?1, ?2, ?3)",
        (
            "chat-mixed",
            r#"["changes","files",{"webPage":7}]"#,
            r#""files""#,
        ),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO right_pane_tabs(chat_id, open_json, shown) VALUES(?1, ?2, ?3)",
        ("chat-only-files", r#"["files"]"#, r#""files""#),
    )
    .unwrap();
    drop(conn);

    let reopened = SettingsStore::open(&path).unwrap();
    let loaded = reopened.right_pane_tabs().unwrap();
    let find = |id: &str| {
        loaded
            .iter()
            .find(|(chat, _)| chat == id)
            .map(|(_, tabs)| tabs.clone())
            .unwrap()
    };
    assert_eq!(
        find("chat-mixed"),
        RightPaneTabs {
            open: vec![RightPaneTab::Changes, RightPaneTab::WebPage(7)],
            shown: None,
        }
    );
    assert_eq!(
        find("chat-only-files"),
        RightPaneTabs {
            open: Vec::new(),
            shown: None,
        }
    );
}
