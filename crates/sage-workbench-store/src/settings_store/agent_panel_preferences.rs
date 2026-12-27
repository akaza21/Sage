use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;
use crate::named::Named;

const ROW: SingleRow = SingleRow {
    table: "agent_panel_preferences",
    columns: &["overview_default_open", "subagent_open_target"],
};

/// Where clicking a subagent row opens its read-only transcript in Agent mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    connection.script(
        "CREATE TABLE IF NOT EXISTS agent_panel_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               overview_default_open INTEGER NOT NULL CHECK (overview_default_open IN (0, 1)),
               subagent_open_target TEXT NOT NULL
                 CHECK (subagent_open_target IN ('rightPane', 'center'))
             ) STRICT;",
    )
}

impl SettingsStore {
    pub fn agent_panel_preferences(&self) -> AppResult<AgentPanelPreferences> {
        let stored = ROW.read(&self.read_connection(), |row| {
            let Named(subagent_open_target) = row.get(1)?;
            Ok(AgentPanelPreferences {
                overview_default_open: row.get(0)?,
                subagent_open_target,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_agent_panel_preferences(
        &self,
        prefs: AgentPanelPreferences,
    ) -> AppResult<AgentPanelPreferences> {
        let target = Named(prefs.subagent_open_target);
        ROW.save(&self.lock(), params![prefs.overview_default_open, target])?;
        Ok(prefs)
    }
}
