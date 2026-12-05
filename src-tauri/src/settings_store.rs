use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, params};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

mod access;
mod chat_access;
mod notifications;
pub use notifications::NotificationPreference;
mod agent_chat_split;
mod agent_rail_view;
mod artifact_preferences;
mod browser_developer;
mod browser_download_folder;
mod browser_preferences;
mod browser_site_permissions;
mod chat_read_marks;
mod custom_acp_agents;
mod draft_commands;
mod editor_settings;
mod harness_model_listings;
mod harness_overrides;
mod harness_update_check;
mod new_chat_defaults;
mod side_chat;
mod starred_models;
mod terminal_dock;
mod title_preferences;
mod voice_preferences;
mod window_placement;
mod workbench_layout;
pub use access::SessionAccessModes;
pub use agent_chat_split::AgentChatSplit;
pub use agent_rail_view::AgentRailView;
pub use artifact_preferences::ArtifactPreferences;
pub use browser_download_folder::DownloadFolderRecord;
pub use browser_preferences::BrowserPreferences;
pub use browser_site_permissions::{MAX_SITE_ORIGIN_BYTES, MAX_SITE_PERMISSIONS};
pub use chat_access::{ACCESS_CONFIRMATION_MILLIS, forget_removed_chat_access};
#[cfg(test)]
pub(crate) use chat_read_marks::MAX_CHAT_READ_MARKS;
pub use chat_read_marks::{ChatReadMark, ChatReadMarkWrite, ChatReadMarks};
pub use custom_acp_agents::{
    CustomAcpAgent, CustomAcpAgentDraft, MAX_CUSTOM_ACP_AGENTS, custom_acp_number,
    validate_custom_acp_agent,
};
pub use editor_settings::{EditorSettings, EditorValue};
pub use harness_overrides::HarnessOverride;
pub use new_chat_defaults::NewChatDefaults;
use sage_core::error::{AppError, AppResult};
pub use title_preferences::TitlePreferences;
pub use voice_preferences::VoicePreferences;
pub use window_placement::WindowPlacement;
pub use workbench_layout::WorkbenchLayout;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiTheme {
    #[default]
    Dark,
    Light,
    System,
}

impl UiTheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiDensity {
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAppearance {
    pub font_size: u8,
    pub density: UiDensity,
    #[serde(default)]
    pub theme: UiTheme,
}

impl Default for UiAppearance {
    fn default() -> Self {
        Self {
            font_size: 14,
            density: UiDensity::Comfortable,
            theme: UiTheme::Dark,
        }
    }
}

fn admitted_ui(value: UiAppearance) -> AppResult<UiAppearance> {
    if !matches!(value.font_size, 12 | 13 | 14 | 16) {
        return Err(AppError::InvalidRequest(
            "ui appearance is outside the supported values".into(),
        ));
    }
    Ok(value)
}

#[derive(Debug, Clone)]
pub struct SettingsStore(Arc<Mutex<Connection>>);

impl SettingsStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = Connection::open(path).db()?;
        connection.pragma_update(None, "journal_mode", "WAL").db()?;
        connection.pragma_update(None, "busy_timeout", 5_000).db()?;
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
            migration
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS ui_appearance (
                   singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                   font_size INTEGER NOT NULL CHECK (font_size IN (12, 13, 14, 16)),
                   density TEXT NOT NULL CHECK (density IN ('comfortable', 'compact'))
                 ) STRICT;",
                )
                .db()?;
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
            if !table_has_column(&migration, "ui_appearance", "theme")? {
                migration
                    .execute_batch(
                        "ALTER TABLE ui_appearance
                     ADD COLUMN theme TEXT NOT NULL DEFAULT 'dark'
                     CHECK (theme IN ('dark', 'light', 'system'));",
                    )
                    .db()?;
            }
            // The fixed columns above are the legacy record; values now live
            // in the catalogue's rows, copied from it once.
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
            migration.commit().db()?;
        }
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    #[cfg(test)]
    pub fn in_memory() -> AppResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub fn ui_appearance(&self) -> AppResult<UiAppearance> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .query_row(
                "SELECT font_size, density, theme FROM ui_appearance WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, u8>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => {
                    Ok((14, "comfortable".to_owned(), "dark".to_owned()))
                }
                error => Err(error),
            })
            .and_then(|(font_size, density, theme)| {
                let density =
                    serde_json::from_value(serde_json::Value::String(density)).map_err(|_| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(std::fmt::Error),
                        )
                    })?;
                let theme =
                    serde_json::from_value(serde_json::Value::String(theme)).map_err(|_| {
                        rusqlite::Error::FromSqlConversionFailure(
                            2,
                            rusqlite::types::Type::Text,
                            Box::new(std::fmt::Error),
                        )
                    })?;
                Ok(UiAppearance {
                    font_size,
                    density,
                    theme,
                })
            })
            .db()
    }

    pub fn set_ui_appearance(&self, value: UiAppearance) -> AppResult<UiAppearance> {
        let value = admitted_ui(value)?;
        let density = match value.density {
            UiDensity::Comfortable => "comfortable",
            UiDensity::Compact => "compact",
        };
        let theme = value.theme.as_str();
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO ui_appearance(singleton, font_size, density, theme) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(singleton) DO UPDATE SET
               font_size=excluded.font_size,
               density=excluded.density,
               theme=excluded.theme",
                params![value.font_size, density, theme],
            )
            .db()?;
        Ok(value)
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
        };
        assert_eq!(store.set_ui_appearance(value).unwrap(), value);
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
        };
        SettingsStore::open(&path)
            .unwrap()
            .set_ui_appearance(value)
            .unwrap();
        assert_eq!(
            SettingsStore::open(&path).unwrap().ui_appearance().unwrap(),
            value
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
