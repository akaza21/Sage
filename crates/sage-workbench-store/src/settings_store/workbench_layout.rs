use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const EDITOR_TOOL_RAIL: (u16, u16, u16) = (200, 272, 420);

const AGENT_SIDEBAR: (u16, u16, u16) = (256, 256, 456);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchWindowMode {
    #[default]
    Agent,
    Editor,
}

impl WorkbenchWindowMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Editor => "editor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkbenchLayout {
    pub editor_tool_rail_width: f64,
    pub window_mode: WorkbenchWindowMode,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_sidebar_width: Option<f64>,

    #[serde(default)]
    pub agent_pane_open: bool,

    #[serde(default)]
    pub agent_pane_maximized: bool,
}

fn clamped(value: f64, (min, default, max): (u16, u16, u16)) -> u16 {
    if value.is_finite() {
        value.round().clamp(f64::from(min), f64::from(max)) as u16
    } else {
        default
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS workbench_layout (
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
        .db()?;
    Ok(())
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
                window_mode: if mode == "editor" {
                    WorkbenchWindowMode::Editor
                } else {
                    WorkbenchWindowMode::Agent
                },
                agent_sidebar_width: sidebar.map(f64::from),
                agent_pane_open: open,
                agent_pane_maximized: open && maximized,
            }),
        )
    }

    pub fn set_workbench_layout(&self, layout: WorkbenchLayout) -> AppResult<WorkbenchLayout> {
        let rail = clamped(layout.editor_tool_rail_width, EDITOR_TOOL_RAIL);
        let sidebar = layout
            .agent_sidebar_width
            .map(|width| clamped(width, AGENT_SIDEBAR));

        let maximized = layout.agent_pane_open && layout.agent_pane_maximized;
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
                    layout.window_mode.as_str(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(rail: f64, mode: WorkbenchWindowMode, sidebar: Option<f64>) -> WorkbenchLayout {
        WorkbenchLayout {
            editor_tool_rail_width: rail,
            window_mode: mode,
            agent_sidebar_width: sidebar,
            agent_pane_open: false,
            agent_pane_maximized: false,
        }
    }

    fn with_pane(layout: WorkbenchLayout, open: bool, maximized: bool) -> WorkbenchLayout {
        WorkbenchLayout {
            agent_pane_open: open,
            agent_pane_maximized: maximized,
            ..layout
        }
    }

    #[test]
    fn a_stored_layout_is_clamped_and_survives_reopening_its_store() {
        let directory =
            std::env::temp_dir().join(format!("sage-settings-layout-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.db");
        {
            let store = SettingsStore::open(&path).unwrap();
            assert_eq!(store.workbench_layout().unwrap(), None);
            assert_eq!(
                store
                    .set_workbench_layout(with_pane(
                        layout(999.0, WorkbenchWindowMode::Editor, Some(12.0)),
                        true,
                        true
                    ))
                    .unwrap(),
                with_pane(
                    layout(420.0, WorkbenchWindowMode::Editor, Some(256.0)),
                    true,
                    true
                )
            );
        }
        {
            let store = SettingsStore::open(&path).unwrap();
            assert_eq!(
                store.workbench_layout().unwrap(),
                Some(with_pane(
                    layout(420.0, WorkbenchWindowMode::Editor, Some(256.0)),
                    true,
                    true
                ))
            );

            assert_eq!(
                store
                    .set_workbench_layout(with_pane(
                        layout(f64::NAN, WorkbenchWindowMode::Agent, None),
                        false,
                        true
                    ))
                    .unwrap(),
                layout(272.0, WorkbenchWindowMode::Agent, None)
            );
        }
        assert_eq!(
            SettingsStore::open(&path)
                .unwrap()
                .workbench_layout()
                .unwrap(),
            Some(layout(272.0, WorkbenchWindowMode::Agent, None))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_wire_record_is_closed() {
        let admitted: WorkbenchLayout = serde_json::from_value(serde_json::json!({
            "editorToolRailWidth": 300.5, "windowMode": "editor", "agentSidebarWidth": 380,
            "agentPaneOpen": true
        }))
        .unwrap();
        assert_eq!(
            admitted,
            with_pane(
                layout(300.5, WorkbenchWindowMode::Editor, Some(380.0)),
                true,
                false
            )
        );
        for refused in [
            serde_json::json!({"editorToolRailWidth": 300, "windowMode": "split"}),
            serde_json::json!({"editorToolRailWidth": 300, "windowMode": "agent", "overview": true}),
            serde_json::json!({"windowMode": "agent"}),
        ] {
            assert!(serde_json::from_value::<WorkbenchLayout>(refused).is_err());
        }
    }
}
