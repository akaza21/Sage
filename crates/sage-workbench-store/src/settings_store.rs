use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::Connection;
use sage_db::error::SqliteResultExt;

pub(crate) mod access;
pub(crate) mod agent_chat_split;
pub(crate) mod agent_panel_preferences;
pub(crate) mod agent_rail_view;
pub(crate) mod archived_threads;
pub(crate) mod artifact_preferences;
mod backup;
pub(crate) mod browser_preferences;
pub(crate) mod browser_tabs;
pub(crate) mod chat_access;
pub(crate) mod chat_access_draft;
pub(crate) mod chat_read_marks;
mod codex_asking_modes;
pub(crate) mod custom_acp_agents;
pub(crate) mod device_preferences;
mod draft_commands;
pub(crate) mod editor_open_tabs;
pub(crate) mod editor_settings;
mod harness_model_listings;
pub(crate) mod harness_overrides;
mod harness_update_check;
mod keyboard_shortcuts;
mod last_seen;
pub(crate) mod new_chat_defaults;
pub(crate) mod notifications;
mod onboarding;
mod project_editor_settings;
pub(crate) mod pull_requests;
pub(crate) mod remote_hosts;
pub(crate) mod remote_hosts_types;
pub(crate) mod review_authorship;
pub(crate) mod review_snapshots;
pub(crate) mod saved_thread_views;
mod side_chat;
pub(crate) mod sidebar_enrichment;
mod starred_models;
pub(crate) mod surface_preferences;
mod terminal_dock;
mod theme_colors;
mod title_preferences;
pub(crate) mod transcript_display;
mod tray_preferences;
mod turn_access;
pub(crate) mod ui_appearance;
pub(crate) mod unsent_work;
pub(crate) mod voice_preferences;
pub(crate) mod window_placement;
pub(crate) mod workbench_layout;

pub(crate) use chat_read_marks::{ChatReadMark, ChatReadMarkWrite};
use sage_core::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub struct SettingsStore(Arc<Mutex<Connection>>, Arc<Mutex<Connection>>);

impl SettingsStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = connect(path)?;
        let legacy_pull_requests_backed_up =
            pull_requests::backup_before_migrate(&connection, path)?;
        let two_level_layout_backed_up =
            workbench_layout::backup_before_migrate(&connection, path)?;
        {
            let migration = connection.transaction().db()?;
            migration
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS editor_appearance (
                   singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                   font_size INTEGER NOT NULL CHECK (font_size IN (12, 13, 14, 16)),
                   tab_size INTEGER NOT NULL CHECK (tab_size IN (2, 4, 8)),
                   word_wrap INTEGER NOT NULL CHECK (word_wrap IN (0, 1)),
                   line_numbers INTEGER NOT NULL DEFAULT 1 CHECK (line_numbers IN (0, 1)),
                   show_whitespace INTEGER NOT NULL DEFAULT 0 CHECK (show_whitespace IN (0, 1))
                 ) STRICT;",
                )
                .db()?;
            migration
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS session_access_mode (
                   singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                   mode TEXT NOT NULL CHECK (mode IN ('readOnly', 'ask', 'workspaceWrite'))
                 ) STRICT;",
                )
                .db()?;
            access::migrate(&migration)?;
            chat_access::migrate(&migration)?;
            turn_access::migrate(&migration)?;
            if !table_has_column(&migration, "editor_appearance", "line_numbers")? {
                migration
                    .execute_batch(
                        "ALTER TABLE editor_appearance
                     ADD COLUMN line_numbers INTEGER NOT NULL DEFAULT 1
                     CHECK (line_numbers IN (0, 1));",
                    )
                    .db()?;
            }
            if !table_has_column(&migration, "editor_appearance", "show_whitespace")? {
                migration
                    .execute_batch(
                        "ALTER TABLE editor_appearance
                     ADD COLUMN show_whitespace INTEGER NOT NULL DEFAULT 0
                     CHECK (show_whitespace IN (0, 1));",
                    )
                    .db()?;
            }
            ui_appearance::migrate(&migration, table_has_column)?;
            editor_settings::migrate(&migration)?;
            editor_open_tabs::migrate(&migration)?;
            project_editor_settings::migrate(&migration)?;
            browser_preferences::migrate(&migration)?;
            browser_tabs::migrate(&migration)?;
            agent_chat_split::migrate(&migration)?;
            agent_rail_view::migrate(&migration)?;
            agent_panel_preferences::migrate(&migration)?;
            artifact_preferences::migrate(&migration)?;
            harness_update_check::migrate(&migration)?;
            harness_model_listings::migrate(&migration)?;
            harness_overrides::migrate(&migration)?;
            chat_read_marks::migrate(&migration)?;
            terminal_dock::migrate(&migration)?;
            title_preferences::migrate(&migration)?;
            transcript_display::migrate(&migration)?;
            voice_preferences::migrate(&migration)?;
            workbench_layout::migrate(&migration, two_level_layout_backed_up)?;
            new_chat_defaults::migrate(&migration)?;
            custom_acp_agents::migrate(&migration).db()?;
            draft_commands::migrate(&migration)?;
            starred_models::migrate(&migration)?;
            saved_thread_views::migrate(&migration)?;
            archived_threads::migrate(&migration)?;
            window_placement::migrate(&migration)?;
            pull_requests::migrate(&migration, legacy_pull_requests_backed_up)?;
            remote_hosts::migrate(&migration)?;
            device_preferences::migrate(&migration)?;
            sidebar_enrichment::migrate(&migration)?;
            surface_preferences::migrate(&migration)?;
            tray_preferences::migrate(&migration)?;
            keyboard_shortcuts::migrate(&migration)?;
            last_seen::migrate(&migration)?;
            onboarding::migrate(&migration)?;
            // P3-6: drop retired browser developer-mode and CDP audit tables; PR-04b: drop the
            // never-wired Overview section prefs and per-chat open state (now `agent_panel_preferences`).
            migration
                .execute_batch(
                    "DROP TABLE IF EXISTS browser_developer_mode;
                     DROP TABLE IF EXISTS browser_cdp_audit;
                     DROP TABLE IF EXISTS overview_section_preferences;
                     DROP TABLE IF EXISTS agent_overview_state;",
                )
                .db()?;
            migration.commit().db()?;
        }
        let unsent = connect(path)?;
        unsent_work::migrate(&unsent)?;
        Ok(Self(
            Arc::new(Mutex::new(connection)),
            Arc::new(Mutex::new(unsent)),
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> AppResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub fn shrink_memory(&self) {
        if let Ok(conn) = self.0.try_lock() {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }
}

fn connect(path: &Path) -> AppResult<Connection> {
    let connection = Connection::open(path).db()?;
    connection.pragma_update(None, "journal_mode", "WAL").db()?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .db()?;
    connection.pragma_update(None, "busy_timeout", 5_000).db()?;
    connection.pragma_update(None, "cache_size", -512).db()?;
    connection
        .pragma_update(None, "wal_autocheckpoint", 256)
        .db()?;
    connection
        .pragma_update(None, "journal_size_limit", 4 * 1024 * 1024)
        .db()?;
    Ok(connection)
}

fn table_has_column(connection: &Connection, table: &str, column: &str) -> AppResult<bool> {
    let pragma = match table {
        "editor_appearance" => "PRAGMA table_info(editor_appearance)",
        "saved_thread_views" => "PRAGMA table_info(saved_thread_views)",
        "ui_appearance" => "PRAGMA table_info(ui_appearance)",
        "workbench_layout" => "PRAGMA table_info(workbench_layout)",
        _ => {
            return Err(AppError::InvalidRequest(
                "unsupported settings table for migration check".into(),
            ));
        }
    };
    let mut statement = connection.prepare(pragma).db()?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(1))
        .db()?;
    for name in names {
        if name.db()? == column {
            return Ok(true);
        }
    }
    Ok(false)
}
