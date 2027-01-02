use std::path::Path;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::columns::add_column;
use sage_db::query::Query;
use sage_domain::chat::WorkbenchLayout;

use super::SettingsStore;
use super::backup::{backup_once, table_sql};
use super::single_row::SingleRow;
use crate::named::Named;

const ROW: SingleRow = SingleRow {
    table: "workbench_layout",
    columns: &[
        "editor_tool_rail_width",
        "window_mode",
        "agent_sidebar_width",
        "agent_pane_open",
        "agent_pane_maximized",
        "agent_pane_width",
        "agent_overview_percent",
        "editor_panel_height",
    ],
};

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

pub(super) fn needs_upgrade(connection: &Connection) -> AppResult<bool> {
    has_two_levels(connection)
}

pub(super) fn backup_before_migrate(connection: &Connection, path: &Path) -> AppResult<bool> {
    Ok(has_two_levels(connection)? && backup_once(connection, path, "pre-surface-level.bak"))
}

pub(super) fn migrate(connection: &Connection, two_level_backed_up: bool) -> AppResult<()> {
    if two_level_backed_up {
        replace_two_level_table(connection)?;
    } else {
        connection.script(CREATE_TABLE)?;
    }
    for (column, min, max) in [
        ("agent_pane_width", 280, 1200),
        ("agent_overview_percent", 20, 80),
        ("editor_panel_height", 77, 3000),
    ] {
        let definition =
            format!("INTEGER CHECK ({column} IS NULL OR {column} BETWEEN {min} AND {max})");
        add_column(connection, ROW.table, column, &definition)?;
    }
    Ok(())
}

fn replace_two_level_table(connection: &Connection) -> AppResult<()> {
    connection.script(&format!(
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
}

fn read_in(connection: &Connection) -> AppResult<Option<WorkbenchLayout>> {
    ROW.read(connection, |row| {
        let Named(window_mode) = row.get(1)?;
        let agent_pane_open = row.get(3)?;
        Ok(WorkbenchLayout {
            editor_tool_rail_width: row.get(0)?,
            window_mode,
            agent_sidebar_width: row.get(2)?,
            agent_pane_open,
            agent_pane_maximized: agent_pane_open && row.get(4)?,
            agent_pane_width: row.get(5)?,
            agent_overview_percent: row.get(6)?,
            editor_panel_height: row.get(7)?,
        })
    })
}

impl SettingsStore {
    pub fn workbench_layout(&self) -> AppResult<Option<WorkbenchLayout>> {
        read_in(&self.read_connection())
    }

    pub fn set_workbench_layout(&self, layout: WorkbenchLayout) -> AppResult<WorkbenchLayout> {
        let normalized = layout.normalized();
        let _ = self.flush_final_layout(normalized)?;
        Ok(normalized)
    }

    /// Persists `layout` only when its normalized value differs from the
    /// already-committed row, returning `true` if a write occurred and `false`
    /// when coalesced as an unchanged no-op (#1443).
    pub fn flush_final_layout(&self, layout: WorkbenchLayout) -> AppResult<bool> {
        let layout = layout.normalized();
        let connection = self.lock();
        if read_in(&connection)? == Some(layout) {
            return Ok(false);
        }
        ROW.save(
            &connection,
            params![
                layout.editor_tool_rail_width,
                Named(layout.window_mode),
                layout.agent_sidebar_width,
                layout.agent_pane_open,
                layout.agent_pane_maximized,
                layout.agent_pane_width,
                layout.agent_overview_percent,
                layout.editor_panel_height,
            ],
        )?;
        drop(connection);
        self.record_write();
        Ok(true)
    }
}
