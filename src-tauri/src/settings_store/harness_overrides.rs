//! Durable per-harness overrides (`binaryPath` and `configDir`).

use std::path::{Component, Path};

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub const MAX_HARNESS_OVERRIDES: usize = 32;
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

#[cfg(test)]
mod tests {
    use sage_core::error::AppError;

    use super::{HarnessOverride, MAX_HARNESS_OVERRIDES, SettingsStore};

    fn sample_binary(name: &str) -> String {
        if cfg!(windows) {
            format!(r"C:\tools\{name}.exe")
        } else {
            format!("/usr/local/bin/{name}")
        }
    }

    fn sample_dir(name: &str) -> String {
        if cfg!(windows) {
            format!(r"C:\config\{name}")
        } else {
            format!("/tmp/config-{name}")
        }
    }

    #[test]
    fn harness_overrides_persist_update_and_delete_when_cleared() {
        let directory =
            std::env::temp_dir().join(format!("sage-harness-overrides-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let db_path = directory.join("settings.db");

        let store = SettingsStore::open(&db_path).unwrap();
        assert!(store.harness_overrides().unwrap().is_empty());

        let binary = sample_binary("claude");
        let config = sample_dir("claude-work");
        let saved = store
            .set_harness_override("claude-code", Some(&binary), Some(&config))
            .unwrap();
        assert_eq!(
            saved,
            vec![HarnessOverride {
                harness_id: "claude-code".into(),
                binary_path: Some(binary.clone()),
                config_dir: Some(config.clone()),
            }]
        );
        drop(store);

        let reopened = SettingsStore::open(&db_path).unwrap();
        assert_eq!(reopened.harness_overrides().unwrap(), saved);
        let cleared = reopened
            .set_harness_override("claude-code", Some("   "), None)
            .unwrap();
        assert!(cleared.is_empty());
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn harness_overrides_reject_relative_unc_and_enforce_bound() {
        let store = SettingsStore::in_memory().unwrap();
        assert!(matches!(
            store.set_harness_override("codex", Some("bin/codex"), None),
            Err(AppError::InvalidRequest(_))
        ));
        assert!(matches!(
            store.set_harness_override("codex", Some(r"\\server\share\codex.exe"), None),
            Err(AppError::InvalidRequest(_))
        ));
        assert!(matches!(
            store.set_harness_override("codex", Some("/usr/../bin/codex"), None),
            Err(AppError::InvalidRequest(_))
        ));

        for index in 0..MAX_HARNESS_OVERRIDES {
            store
                .set_harness_override(&format!("harness-{index}"), Some(&sample_binary("a")), None)
                .unwrap();
        }
        assert!(matches!(
            store.set_harness_override("harness-overflow", Some(&sample_binary("b")), None),
            Err(AppError::ResourceLimit(_))
        ));
    }
}
