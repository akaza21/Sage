use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;
use sage_project::MAX_PROJECTS;
use serde_json::Value;

use super::SettingsStore;
use super::editor_settings::{
    EditorSettings, admit_change, admit_stored_row, json, read, read_rows,
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS project_editor_settings (
           project_id TEXT NOT NULL CHECK (length(project_id) BETWEEN 1 AND 512),
           key TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 128),
           value TEXT NOT NULL CHECK (json_valid(value)),
           PRIMARY KEY (project_id, key)
         ) STRICT, WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS lsp_server_overrides (
           server_id TEXT PRIMARY KEY CHECK (length(server_id) BETWEEN 1 AND 64),
           binary_path TEXT CHECK (binary_path IS NULL OR length(binary_path) BETWEEN 1 AND 1024),
           enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))
         ) STRICT, WITHOUT ROWID;",
    )
}

impl SettingsStore {
    /// Only the settings this project has of its own.
    pub fn project_editor_settings(&self, project_id: &str) -> AppResult<EditorSettings> {
        let mut settings = EditorSettings::new();
        read_rows(
            &self.read_connection(),
            "SELECT key, value FROM project_editor_settings WHERE project_id = ?1",
            [project_id],
            &mut settings,
        )?;
        Ok(settings)
    }

    /// The person's settings with those of the project on top.
    pub fn editor_settings_in(&self, project_id: &str) -> AppResult<EditorSettings> {
        let connection = self.read_connection();
        let mut settings = read(&connection)?;
        read_rows(
            &connection,
            "SELECT key, value FROM project_editor_settings WHERE project_id = ?1",
            [project_id],
            &mut settings,
        )?;
        Ok(settings)
    }

    /// Without a value the project follows the person's setting again.
    pub fn set_project_editor_setting(
        &self,
        project_id: &str,
        key: &str,
        value: Option<&Value>,
    ) -> AppResult<()> {
        let value = match value {
            Some(value) => match admit_change(key, value)? {
                Some((_, value)) => Some(json(&value).to_string()),
                None => return Ok(()),
            },
            None => None,
        };
        let connection = self.lock();
        match value {
            Some(value) => connection.execute(
                "INSERT INTO project_editor_settings(project_id, key, value) VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id, key) DO UPDATE SET value = excluded.value",
                params![project_id, key, value],
            ),
            None => connection.execute(
                "DELETE FROM project_editor_settings WHERE project_id = ?1 AND key = ?2",
                [project_id, key],
            ),
        }
        .db()?;
        Ok(())
    }

    pub fn clear_project_editor_settings(&self, project_id: &str) -> AppResult<()> {
        self.lock().run(
            "DELETE FROM project_editor_settings WHERE project_id = ?1",
            [project_id],
        )?;
        Ok(())
    }

    pub fn project_of_folder_key(
        &self,
        database: &Database,
        canonical_key: &str,
    ) -> AppResult<Option<String>> {
        database.read_connection().maybe(
            "SELECT p.id
             FROM project_roots r
             JOIN projects p ON p.id = r.project_id
             WHERE r.canonical_key = ?1
               AND p.kind = 'user'
               AND (SELECT COUNT(*) FROM project_roots r2 WHERE r2.project_id = p.id) = 1
             ORDER BY p.last_opened_at DESC, p.id ASC
             LIMIT 1",
            [canonical_key],
            |row| row.get(0),
        )
    }

    pub fn projects_with_unsaved_editor_buffers(
        &self,
        database: &Database,
    ) -> AppResult<Vec<String>> {
        database.read_connection().rows(
            "SELECT DISTINCT project_id FROM editor_buffers",
            [],
            |row| row.get(0),
        )
    }

    pub fn lsp_server_overrides(&self) -> AppResult<BTreeMap<String, (Option<String>, bool)>> {
        let connection = self.read_connection();
        let mut statement = connection
            .prepare("SELECT server_id, binary_path, enabled FROM lsp_server_overrides")
            .db()?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)? != 0,
                ))
            })
            .db()?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (id, path, enabled) = row.db()?;
            out.insert(id, (path, enabled));
        }
        Ok(out)
    }

    pub fn set_lsp_server_override(
        &self,
        server_id: &str,
        binary_path: Option<&str>,
        enabled: bool,
    ) -> AppResult<()> {
        let trimmed = binary_path.map(str::trim).filter(|s| !s.is_empty());
        self.lock()
            .execute(
                "INSERT INTO lsp_server_overrides(server_id, binary_path, enabled) VALUES (?1, ?2, ?3)
                 ON CONFLICT(server_id) DO UPDATE SET binary_path = excluded.binary_path, enabled = excluded.enabled",
                params![server_id, trimmed, i64::from(enabled)],
            )
            .db()?;
        Ok(())
    }

    pub fn clear_lsp_server_override(&self, server_id: &str) -> AppResult<()> {
        self.lock().run(
            "DELETE FROM lsp_server_overrides WHERE server_id = ?1",
            [server_id],
        )?;
        Ok(())
    }
}

pub(super) fn read_all(connection: &Connection) -> AppResult<HashMap<String, EditorSettings>> {
    let mut statement = connection
        .prepare("SELECT project_id, key, value FROM project_editor_settings")
        .db()?;
    let rows = statement
        .query_map([], |row| <(String, String, String)>::try_from(row))
        .db()?;
    let mut by_project: HashMap<String, EditorSettings> = HashMap::new();
    for row in rows {
        let (project_id, key, raw) = row.db()?;
        if !by_project.contains_key(&project_id) && by_project.len() >= MAX_PROJECTS as usize {
            continue;
        }
        admit_stored_row(&key, &raw, by_project.entry(project_id).or_default());
    }
    Ok(by_project)
}

pub(super) fn read_startup_collections(
    conn: &Connection,
) -> AppResult<(HashSet<String>, HashSet<String>, [bool; 3])> {
    let marked = |table: &str| -> HashSet<String> {
        let sql = format!("SELECT chat_id FROM {table} ORDER BY marked_at_ms DESC LIMIT 2048");
        conn.rows(&sql, [], |r| r.get(0))
            .map(HashSet::from_iter)
            .unwrap_or_default()
    };
    let flag = |table: &str, col: &str, default: bool| -> AppResult<bool> {
        Ok(conn
            .maybe(
                &format!("SELECT {col} FROM {table} WHERE singleton = 1"),
                [],
                |r| r.get(0),
            )?
            .unwrap_or(default))
    };
    Ok((
        marked("done_chats"),
        marked("planning_chats"),
        [
            flag("sidebar_enrichment", "show_branches", true)?,
            flag("tray_preferences", "keep_in_tray", true)?,
            flag("onboarding_state", "completed", false)?,
        ],
    ))
}
