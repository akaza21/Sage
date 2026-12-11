use std::path::{Component, Path};

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub(super) const MAX_HARNESS_OVERRIDES: usize = 32;
const MAX_HARNESS_ID_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessOverride {
    pub harness_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS harness_overrides (
               harness_id TEXT PRIMARY KEY,
               binary_path TEXT,
               config_dir TEXT
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn harness_overrides(&self) -> AppResult<Vec<HarnessOverride>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        read_overrides(&connection)
    }

    pub fn set_harness_override(
        &self,
        harness_id: &str,
        binary_path: Option<&str>,
        config_dir: Option<&str>,
    ) -> AppResult<Vec<HarnessOverride>> {
        let id = validate_harness_id(harness_id)?;
        let binary_path = normalize_optional_path(binary_path, "binaryPath")?;
        let config_dir = normalize_optional_path(config_dir, "configDir")?;

        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if binary_path.is_none() && config_dir.is_none() {
            connection
                .execute(
                    "DELETE FROM harness_overrides WHERE harness_id = ?1",
                    params![id],
                )
                .db()?;
            return read_overrides(&connection);
        }

        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM harness_overrides WHERE harness_id = ?1)",
                params![id],
                |row| row.get(0),
            )
            .db()?;
        if !exists {
            let count: i64 = connection
                .query_row("SELECT COUNT(*) FROM harness_overrides", [], |row| {
                    row.get(0)
                })
                .db()?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_HARNESS_OVERRIDES {
                return Err(AppError::ResourceLimit(format!(
                    "at most {MAX_HARNESS_OVERRIDES} harness overrides are allowed"
                )));
            }
        }

        connection
            .execute(
                "INSERT INTO harness_overrides(harness_id, binary_path, config_dir)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(harness_id) DO UPDATE SET
                   binary_path = excluded.binary_path,
                   config_dir = excluded.config_dir",
                params![id, binary_path, config_dir],
            )
            .db()?;
        read_overrides(&connection)
    }
}

fn read_overrides(connection: &Connection) -> AppResult<Vec<HarnessOverride>> {
    let mut statement = connection
        .prepare(
            "SELECT harness_id, binary_path, config_dir
             FROM harness_overrides
             ORDER BY harness_id ASC
             LIMIT ?1",
        )
        .db()?;
    let rows = statement
        .query_map(
            params![i64::try_from(MAX_HARNESS_OVERRIDES).unwrap_or(32)],
            |row| {
                Ok(HarnessOverride {
                    harness_id: row.get(0)?,
                    binary_path: row.get(1)?,
                    config_dir: row.get(2)?,
                })
            },
        )
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}

fn validate_harness_id(raw: &str) -> AppResult<&str> {
    let id = raw.trim();
    if id.is_empty() || id.len() > MAX_HARNESS_ID_BYTES {
        return Err(AppError::InvalidRequest("invalid harness id".into()));
    }
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(AppError::InvalidRequest("invalid harness id".into()));
    }
    Ok(id)
}

fn normalize_optional_path(raw: Option<&str>, field: &str) -> AppResult<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_PATH_BYTES || trimmed.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err(AppError::InvalidRequest(format!(
            "{field} must be a valid local path under {MAX_PATH_BYTES} bytes"
        )));
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err(AppError::InvalidRequest(format!(
            "{field} must be a local path, not a network or UNC path"
        )));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(AppError::InvalidRequest(format!(
            "{field} must be a normalized absolute path"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}
