use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_domain::chat::{WorkbenchLayout, WorkbenchWindowMode};

use super::SettingsStore;
use super::backup::{backup_once, table_sql};

fn mode_as_str(mode: WorkbenchWindowMode) -> &'static str {
    match mode {
        WorkbenchWindowMode::Surface => "surface",
        WorkbenchWindowMode::Agent => "agent",
        WorkbenchWindowMode::Editor => "editor",
    }
}

fn mode_from_str(mode: &str) -> WorkbenchWindowMode {
    match mode {
        "surface" => WorkbenchWindowMode::Surface,
        "editor" => WorkbenchWindowMode::Editor,
        _ => WorkbenchWindowMode::Agent,
    }
}

const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS workbench_layout (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           editor_tool_rail_width INTEGER NOT NULL
             CHECK (editor_tool_rail_width BETWEEN 200 AND 420),
           window_mode TEXT NOT NULL CHECK (window_mode IN ('surface', 'agent', 'editor')),
           agent_sidebar_width INTEGER
             CHECK (agent_sidebar_width IS NULL OR agent_sidebar_width BETWEEN 256 AND 456),
           agent_pane_open INTEGER NOT NULL DEFAULT 0 CHECK (agent_pane_open IN (0, 1)),
           agent_pane_maximized INTEGER NOT NULL DEFAULT 0
             CHECK (agent_pane_maximized IN (0, 1))
         ) STRICT;";

fn has_two_levels(connection: &Connection) -> AppResult<bool> {
    Ok(table_sql(connection, "workbench_layout")?.is_some_and(|sql| !sql.contains("'surface'")))
}

pub(super) fn backup_before_migrate(connection: &Connection, path: &Path) -> AppResult<bool> {
    Ok(has_two_levels(connection)? && backup_once(connection, path, "pre-surface-level.bak"))
}

pub(super) fn migrate(connection: &Connection, two_level_backed_up: bool) -> AppResult<()> {
    if !two_level_backed_up {
        return connection.execute_batch(CREATE_TABLE).db();
    }
    connection
        .execute_batch(&format!(
            "ALTER TABLE workbench_layout RENAME TO workbench_layout_two_levels;
             {CREATE_TABLE}
             INSERT INTO workbench_layout
               (singleton, editor_tool_rail_width, window_mode, agent_sidebar_width,
                agent_pane_open, agent_pane_maximized)
               SELECT singleton, editor_tool_rail_width, window_mode, agent_sidebar_width,
                      agent_pane_open, agent_pane_maximized
               FROM workbench_layout_two_levels;
             DROP TABLE workbench_layout_two_levels;"
        ))
        .db()
}

impl SettingsStore {
    pub fn workbench_layout(&self) -> AppResult<Option<WorkbenchLayout>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT editor_tool_rail_width, window_mode, agent_sidebar_width,
                        agent_pane_open, agent_pane_maximized
                 FROM workbench_layout WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, u16>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<u16>>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()
            .db()?;
        Ok(
            stored.map(|(rail, mode, sidebar, open, maximized)| WorkbenchLayout {
                editor_tool_rail_width: f64::from(rail),
                window_mode: mode_from_str(&mode),
                agent_sidebar_width: sidebar.map(f64::from),
                agent_pane_open: open,
                agent_pane_maximized: open && maximized,
            }),
        )
    }

    pub fn set_workbench_layout(&self, layout: WorkbenchLayout) -> AppResult<WorkbenchLayout> {
        let (rail, sidebar, maximized) = layout.normalized_widths();
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO workbench_layout
                   (singleton, editor_tool_rail_width, window_mode, agent_sidebar_width,
                    agent_pane_open, agent_pane_maximized)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(singleton) DO UPDATE SET
                   editor_tool_rail_width=excluded.editor_tool_rail_width,
                   window_mode=excluded.window_mode,
                   agent_sidebar_width=excluded.agent_sidebar_width,
                   agent_pane_open=excluded.agent_pane_open,
                   agent_pane_maximized=excluded.agent_pane_maximized",
                params![
                    rail,
                    mode_as_str(layout.window_mode),
                    sidebar,
                    layout.agent_pane_open,
                    maximized
                ],
            )
            .db()?;
        Ok(WorkbenchLayout {
            editor_tool_rail_width: f64::from(rail),
            window_mode: layout.window_mode,
            agent_sidebar_width: sidebar.map(f64::from),
            agent_pane_open: layout.agent_pane_open,
            agent_pane_maximized: maximized,
        })
    }
}
