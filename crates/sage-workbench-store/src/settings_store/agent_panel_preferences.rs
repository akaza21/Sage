use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

/// Where clicking a subagent row opens its read-only transcript in Agent mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SubagentOpenTarget {
    /// A closable Subagent tab in the Agent right pane, side by side with the chat.
    #[default]
    RightPane,
    /// The center chat pane via the subagent breadcrumb stack.
    Center,
}

/// Persisted `Settings -> Chats -> Threads` Agent panel preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentPanelPreferences {
    pub overview_default_open: bool,
    pub subagent_open_target: SubagentOpenTarget,
}

impl Default for AgentPanelPreferences {
    fn default() -> Self {
        Self {
            overview_default_open: true,
            subagent_open_target: SubagentOpenTarget::RightPane,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_panel_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               overview_default_open INTEGER NOT NULL CHECK (overview_default_open IN (0, 1)),
               subagent_open_target TEXT NOT NULL
                 CHECK (subagent_open_target IN ('rightPane', 'center'))
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn agent_panel_preferences(&self) -> AppResult<AgentPanelPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT overview_default_open, subagent_open_target
                 FROM agent_panel_preferences WHERE singleton = 1",
                [],
                |row| {
                    let target: String = row.get(1)?;
                    Ok(AgentPanelPreferences {
                        overview_default_open: row.get::<_, i64>(0)? != 0,
                        subagent_open_target: match target.as_str() {
                            "center" => SubagentOpenTarget::Center,
                            _ => SubagentOpenTarget::RightPane,
                        },
                    })
                },
            )
            .optional()
            .db()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_agent_panel_preferences(
        &self,
        prefs: AgentPanelPreferences,
    ) -> AppResult<AgentPanelPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO agent_panel_preferences(
                   singleton, overview_default_open, subagent_open_target
                 ) VALUES (1, ?1, ?2)
                 ON CONFLICT(singleton) DO UPDATE SET
                   overview_default_open = excluded.overview_default_open,
                   subagent_open_target = excluded.subagent_open_target",
                params![
                    i64::from(prefs.overview_default_open),
                    match prefs.subagent_open_target {
                        SubagentOpenTarget::RightPane => "rightPane",
                        SubagentOpenTarget::Center => "center",
                    }
                ],
            )
            .db()?;
        Ok(prefs)
    }
}
