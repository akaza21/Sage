use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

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
    let existing_sql: Option<String> = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_rail_view'",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    match existing_sql {
        None => {
            connection.execute_batch(CREATE_TABLE_SQL).db()?;
        }
        Some(sql) if !sql.contains("'status'") || !sql.contains("show_subtitle") => {
            let legacy: Option<(String, String)> = connection
                .query_row(
                    "SELECT organize, ordering FROM agent_rail_view WHERE singleton = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .db()?;
            connection
                .execute_batch(&format!("DROP TABLE agent_rail_view; {CREATE_TABLE_SQL}"))
                .db()?;
            if let Some((organize, ordering)) = legacy {
                let organize = match organize.as_str() {
                    "list" => "list",
                    "status" => "status",
                    _ => "project",
                };
                let ordering = if ordering == "manual" {
                    "manual"
                } else {
                    "recency"
                };
                connection
                    .execute(
                        "INSERT INTO agent_rail_view(singleton, organize, ordering) VALUES (1, ?1, ?2)",
                        params![organize, ordering],
                    )
                    .db()?;
            }
        }
        Some(_) => {}
    }
    Ok(())
}

impl SettingsStore {
    pub fn agent_rail_view(&self) -> AppResult<AgentRailView> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT organize, ordering, show_subtitle, show_timestamps, show_status_badges, auto_pin
                 FROM agent_rail_view WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()
            .db()?;
        Ok(stored
            .map(
                |(
                    organize,
                    ordering,
                    show_subtitle,
                    show_timestamps,
                    show_status_badges,
                    auto_pin,
                )| {
                    AgentRailView {
                        organize: match organize.as_str() {
                            "list" => AgentRailOrganize::List,
                            "status" => AgentRailOrganize::Status,
                            _ => AgentRailOrganize::Project,
                        },
                        ordering: if ordering == "manual" {
                            AgentRailOrdering::Manual
                        } else {
                            AgentRailOrdering::Recency
                        },
                        show_subtitle: show_subtitle != 0,
                        show_timestamps: show_timestamps != 0,
                        show_status_badges: show_status_badges != 0,
                        auto_pin: auto_pin != 0,
                    }
                },
            )
            .unwrap_or_default())
    }

    pub fn set_agent_rail_view(&self, value: AgentRailView) -> AppResult<AgentRailView> {
        let organize = match value.organize {
            AgentRailOrganize::Project => "project",
            AgentRailOrganize::Status => "status",
            AgentRailOrganize::List => "list",
        };
        let ordering = match value.ordering {
            AgentRailOrdering::Recency => "recency",
            AgentRailOrdering::Manual => "manual",
        };
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO agent_rail_view(
                   singleton, organize, ordering, show_subtitle, show_timestamps, show_status_badges, auto_pin
                 ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(singleton) DO UPDATE SET
                   organize = excluded.organize,
                   ordering = excluded.ordering,
                   show_subtitle = excluded.show_subtitle,
                   show_timestamps = excluded.show_timestamps,
                   show_status_badges = excluded.show_status_badges,
                   auto_pin = excluded.auto_pin",
                params![
                    organize,
                    ordering,
                    i64::from(value.show_subtitle),
                    i64::from(value.show_timestamps),
                    i64::from(value.show_status_badges),
                    i64::from(value.auto_pin),
                ],
            )
            .db()?;
        Ok(value)
    }
}
