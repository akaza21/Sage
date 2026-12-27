use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::backup::table_sql;
use super::single_row::SingleRow;
use crate::named::Named;

const ROW: SingleRow = SingleRow {
    table: "agent_rail_view",
    columns: &[
        "organize",
        "ordering",
        "show_subtitle",
        "show_timestamps",
        "show_status_badges",
        "auto_pin",
    ],
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRailOrganize {
    #[default]
    Project,
    Status,
    List,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRailOrdering {
    #[default]
    Recency,
    Manual,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRailView {
    pub organize: AgentRailOrganize,
    pub ordering: AgentRailOrdering,
    #[serde(default)]
    pub show_subtitle: bool,
    #[serde(default = "default_true")]
    pub show_timestamps: bool,
    #[serde(default = "default_true")]
    pub show_status_badges: bool,
    #[serde(default)]
    pub auto_pin: bool,
}

impl Default for AgentRailView {
    fn default() -> Self {
        Self {
            organize: AgentRailOrganize::Project,
            ordering: AgentRailOrdering::Recency,
            show_subtitle: false,
            show_timestamps: true,
            show_status_badges: true,
            auto_pin: false,
        }
    }
}

const CREATE_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS agent_rail_view (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  organize TEXT NOT NULL CHECK (organize IN ('project', 'status', 'list')),
  ordering TEXT NOT NULL CHECK (ordering IN ('recency', 'manual')),
  show_subtitle INTEGER NOT NULL DEFAULT 0 CHECK (show_subtitle IN (0, 1)),
  show_timestamps INTEGER NOT NULL DEFAULT 1 CHECK (show_timestamps IN (0, 1)),
  show_status_badges INTEGER NOT NULL DEFAULT 1 CHECK (show_status_badges IN (0, 1)),
  auto_pin INTEGER NOT NULL DEFAULT 0 CHECK (auto_pin IN (0, 1))
) STRICT;";

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    let current = |sql: String| sql.contains("'status'") && sql.contains("show_subtitle");
    if table_sql(connection, ROW.table)?.is_none_or(current) {
        return connection.script(CREATE_TABLE_SQL);
    }
    let legacy = connection.maybe(
        "SELECT organize, ordering FROM agent_rail_view WHERE singleton = 1",
        [],
        |row| <(Named<AgentRailOrganize>, Named<AgentRailOrdering>)>::try_from(row),
    )?;
    connection.script(&format!("DROP TABLE agent_rail_view; {CREATE_TABLE_SQL}"))?;
    if let Some((organize, ordering)) = legacy {
        connection.run(
            "INSERT INTO agent_rail_view(singleton, organize, ordering) VALUES (1, ?1, ?2)",
            params![organize, ordering],
        )?;
    }
    Ok(())
}

impl SettingsStore {
    pub fn agent_rail_view(&self) -> AppResult<AgentRailView> {
        let stored = ROW.read(&self.read_connection(), |row| {
            let (Named(organize), Named(ordering)) = (row.get(0)?, row.get(1)?);
            Ok(AgentRailView {
                organize,
                ordering,
                show_subtitle: row.get(2)?,
                show_timestamps: row.get(3)?,
                show_status_badges: row.get(4)?,
                auto_pin: row.get(5)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_agent_rail_view(&self, value: AgentRailView) -> AppResult<AgentRailView> {
        ROW.save(
            &self.lock(),
            params![
                Named(value.organize),
                Named(value.ordering),
                value.show_subtitle,
                value.show_timestamps,
                value.show_status_badges,
                value.auto_pin,
            ],
        )?;
        Ok(value)
    }
}
