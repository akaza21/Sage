use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_domain::resource::ResourceRef;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_PROJECTS: i64 = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorPlace {
    pub cursor: usize,
    pub scroll_top: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedEditorTab {
    File {
        resource: ResourceRef,
        place: EditorPlace,
    },
    Diff {
        resource: ResourceRef,
        #[serde(default, rename = "commit")]
        committed: Option<CommittedChange>,
    },
}

/// The commit or the pull request whose change of a file a Diff tab shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CommittedChange {
    Commit(String),
    PullRequest {
        number: u64,
        base: String,
        head: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedEditorSide {
    pub tabs: Vec<SavedEditorTab>,
    pub active: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedEditorTabs {
    pub active_side: SavedEditorSide,
    pub other_side: Option<SavedEditorSide>,
    pub right_is_active: bool,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS editor_open_tabs (
           project_id TEXT PRIMARY KEY CHECK (length(project_id) BETWEEN 1 AND 512),
           tabs TEXT NOT NULL CHECK (json_valid(tabs)),
           saved_order INTEGER NOT NULL
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn editor_open_tabs(&self, project_id: &str) -> AppResult<Option<SavedEditorTabs>> {
        let raw: Option<String> = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .query_row(
                "SELECT tabs FROM editor_open_tabs WHERE project_id = ?1",
                [project_id],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(unreadable))
            .transpose()
    }

    pub fn set_editor_open_tabs(&self, project_id: &str, tabs: &SavedEditorTabs) -> AppResult<()> {
        let raw = serde_json::to_string(tabs).map_err(unreadable)?;
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "INSERT INTO editor_open_tabs(project_id, tabs, saved_order)
                 VALUES (?1, ?2, (SELECT COALESCE(MAX(saved_order), 0) + 1 FROM editor_open_tabs))
                 ON CONFLICT(project_id) DO UPDATE SET
                   tabs = excluded.tabs, saved_order = excluded.saved_order",
                params![project_id, raw],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM editor_open_tabs WHERE project_id NOT IN (
                   SELECT project_id FROM editor_open_tabs ORDER BY saved_order DESC LIMIT ?1
                 )",
                [MAX_PROJECTS],
            )
            .db()?;
        transaction.commit().db()
    }

    pub fn clear_editor_open_tabs(&self, project_id: &str) -> AppResult<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execute(
                "DELETE FROM editor_open_tabs WHERE project_id = ?1",
                [project_id],
            )
            .db()?;
        Ok(())
    }
}

fn unreadable(error: serde_json::Error) -> AppError {
    AppError::InvalidRequest(format!(
        "the list of open editor tabs is not usable: {error}"
    ))
}
