use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::Connection;
use sage_db::error::SqliteResultExt;

pub(crate) mod access;
pub(crate) mod agent_chat_split;
pub(crate) mod agent_rail_view;
pub(crate) mod artifact_preferences;
pub(crate) mod browser_developer;
pub(crate) mod browser_download_folder;
pub(crate) mod browser_preferences;
pub(crate) mod browser_site_permissions;
pub(crate) mod chat_access;
pub(crate) mod chat_access_draft;
pub(crate) mod chat_goals;
pub(crate) mod chat_pull_requests;
pub(crate) mod chat_read_marks;
pub(crate) mod custom_acp_agents;
mod draft_commands;
pub(crate) mod editor_settings;
mod harness_model_listings;
pub(crate) mod harness_overrides;
mod harness_update_check;
pub(crate) mod new_chat_defaults;
pub(crate) mod notifications;
pub(crate) mod overview_section_preferences;
mod side_chat;
mod starred_models;
mod terminal_dock;
mod title_preferences;
pub(crate) mod ui_appearance;
pub(crate) mod voice_preferences;
pub(crate) mod window_placement;
pub(crate) mod workbench_layout;
#[cfg(test)]
pub(crate) use chat_read_marks::MAX_CHAT_READ_MARKS;
pub(crate) use chat_read_marks::{ChatReadMark, ChatReadMarkWrite};
use sage_core::error::{AppError, AppResult};
#[cfg(test)]
pub(crate) use ui_appearance::{UiAppearance, UiDensity, UiTheme};

#[derive(Debug, Clone)]
pub struct SettingsStore(Arc<Mutex<Connection>>);

impl SettingsStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = Connection::open(path).db()?;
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
            browser_preferences::migrate(&migration)?;
            browser_developer::migrate(&migration)?;
            agent_chat_split::migrate(&migration)?;
            agent_rail_view::migrate(&migration)?;
            artifact_preferences::migrate(&migration)?;
            harness_update_check::migrate(&migration)?;
            harness_model_listings::migrate(&migration)?;
            harness_overrides::migrate(&migration)?;
            chat_read_marks::migrate(&migration)?;
            browser_download_folder::migrate(&migration)?;
            browser_site_permissions::migrate(&migration)?;
            terminal_dock::migrate(&migration)?;
            title_preferences::migrate(&migration)?;
            voice_preferences::migrate(&migration)?;
            workbench_layout::migrate(&migration)?;
            new_chat_defaults::migrate(&migration)?;
            custom_acp_agents::migrate(&migration).db()?;
            draft_commands::migrate(&migration)?;
            starred_models::migrate(&migration)?;
            window_placement::migrate(&migration)?;
            overview_section_preferences::migrate(&migration)?;
            chat_goals::migrate(&migration)?;
            chat_pull_requests::migrate(&migration)?;
            migration.commit().db()?;
        }
        Ok(Self(Arc::new(Mutex::new(connection))))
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

fn table_has_column(connection: &Connection, table: &str, column: &str) -> AppResult<bool> {
    let pragma = match table {
        "editor_appearance" => "PRAGMA table_info(editor_appearance)",
        "ui_appearance" => "PRAGMA table_info(ui_appearance)",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_only_the_bounded_ui_appearance_values() {
        let store = SettingsStore::in_memory().unwrap();
        assert_eq!(store.ui_appearance().unwrap(), UiAppearance::default());
        let value = UiAppearance {
            font_size: 16,
            density: UiDensity::Compact,
            theme: UiTheme::Light,
            ..UiAppearance::default()
        };
        assert_eq!(store.set_ui_appearance(value.clone()).unwrap(), value);
        assert_eq!(store.ui_appearance().unwrap(), value);
        assert!(
            store
                .set_ui_appearance(UiAppearance {
                    font_size: 11,
                    ..value
                })
                .is_err()
        );
    }

    #[test]
    fn restores_the_ui_appearance_after_reopening_its_sqlite_store() {
        let directory =
            std::env::temp_dir().join(format!("sage-settings-ui-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.db");
        let value = UiAppearance {
            font_size: 12,
            density: UiDensity::Compact,
            theme: UiTheme::Light,
            ..UiAppearance::default()
        };
        SettingsStore::open(&path)
            .unwrap()
            .set_ui_appearance(value.clone())
            .unwrap();
        assert_eq!(
            SettingsStore::open(&path).unwrap().ui_appearance().unwrap(),
            value
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
