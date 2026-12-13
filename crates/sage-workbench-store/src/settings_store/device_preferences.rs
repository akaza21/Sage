//! Persisted local & extensible remote device preferences.
//!
//! On startup, `local_device_name` defaults to the OS-detected host name
//! (`sage_acp_core::detect_local_device_name`), can be renamed in Settings,
//! and stores an extensible list of remote execution hosts.

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_core::{detect_local_device_name, sanitize_device_name};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub const MAX_REMOTE_DEVICES: usize = 32;
pub const LOCAL_DEVICE_ID: &str = "local";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DevicePreferences {
    /// Display name for the local machine (auto-detected from OS unless renamed).
    pub local_device_name: String,
    /// True when the user explicitly renamed the local device in Settings.
    pub custom_local_name: bool,
    /// Auto-detected OS name (not persisted as authoritative, always refreshed at runtime).
    pub detected_os_name: String,
    /// Extensible list of linked remote execution hosts (for future remote runner support).
    #[serde(default)]
    pub remote_devices: Vec<DeviceEntry>,
}

impl DevicePreferences {
    pub fn detected_default() -> Self {
        let detected = detect_local_device_name();
        Self {
            local_device_name: detected.clone(),
            custom_local_name: false,
            detected_os_name: detected,
            remote_devices: Vec::new(),
        }
    }

    pub fn local_entry(&self) -> DeviceEntry {
        DeviceEntry {
            id: LOCAL_DEVICE_ID.to_owned(),
            name: self.local_device_name.clone(),
            kind: DeviceKind::Local,
            address: None,
            last_seen_ms: None,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS device_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               local_device_name TEXT NOT NULL,
               custom_local_name INTEGER NOT NULL DEFAULT 0 CHECK (custom_local_name IN (0, 1)),
               remote_devices_json TEXT NOT NULL DEFAULT '[]'
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    /// Reads persisted device preferences, auto-detecting and seeding the OS
    /// machine name on first run (or whenever no custom name has been saved).
    pub fn device_preferences(&self) -> AppResult<DevicePreferences> {
        let detected = detect_local_device_name();
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row: Option<(String, i64, String)> = connection
            .query_row(
                "SELECT local_device_name, custom_local_name, remote_devices_json
                 FROM device_preferences WHERE singleton = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .db()?;
        let Some((stored_name, custom_flag, remote_json)) = row else {
            let _ = connection.execute(
                "INSERT OR IGNORE INTO device_preferences(
                   singleton, local_device_name, custom_local_name, remote_devices_json
                 ) VALUES (1, ?1, 0, '[]')",
                params![detected],
            );
            return Ok(DevicePreferences {
                local_device_name: detected.clone(),
                custom_local_name: false,
                detected_os_name: detected,
                remote_devices: Vec::new(),
            });
        };
        let custom_local_name = custom_flag != 0;
        let local_device_name = if custom_local_name {
            sanitize_device_name(&stored_name).unwrap_or_else(|| detected.clone())
        } else {
            if stored_name != detected {
                let _ = connection.execute(
                    "UPDATE device_preferences SET local_device_name = ?1 WHERE singleton = 1 AND custom_local_name = 0",
                    params![detected],
                );
            }
            detected.clone()
        };
        let remote_devices = serde_json::from_str::<Vec<DeviceEntry>>(&remote_json)
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.kind == DeviceKind::Remote && !d.id.trim().is_empty())
            .take(MAX_REMOTE_DEVICES)
            .collect();
        Ok(DevicePreferences {
            local_device_name,
            custom_local_name,
            detected_os_name: detected,
            remote_devices,
        })
    }

    /// Renames the local device (`Some(name)`) or resets to the auto-detected OS name (`None` or empty).
    pub fn set_local_device_name(&self, name: Option<&str>) -> AppResult<DevicePreferences> {
        let detected = detect_local_device_name();
        let (final_name, custom_local_name) = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let sanitized = sanitize_device_name(raw).ok_or_else(|| {
                    AppError::InvalidRequest("Device name cannot be empty.".into())
                })?;
                let is_custom = sanitized != detected;
                (sanitized, is_custom)
            }
            None => (detected.clone(), false),
        };
        let existing = self.device_preferences()?;
        let remote_json = serde_json::to_string(&existing.remote_devices)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO device_preferences(
                   singleton, local_device_name, custom_local_name, remote_devices_json
                 ) VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(singleton) DO UPDATE SET
                   local_device_name = excluded.local_device_name,
                   custom_local_name = excluded.custom_local_name,
                   remote_devices_json = excluded.remote_devices_json",
                params![final_name, i64::from(custom_local_name), remote_json],
            )
            .db()?;
        Ok(DevicePreferences {
            local_device_name: final_name,
            custom_local_name,
            detected_os_name: detected,
            remote_devices: existing.remote_devices,
        })
    }

    /// Saves the extensible list of linked remote devices (bounded to `MAX_REMOTE_DEVICES`).
    pub fn set_remote_devices(&self, devices: Vec<DeviceEntry>) -> AppResult<DevicePreferences> {
        let existing = self.device_preferences()?;
        let mut clean = Vec::with_capacity(devices.len().min(MAX_REMOTE_DEVICES));
        for mut entry in devices.into_iter().take(MAX_REMOTE_DEVICES) {
            if entry.kind != DeviceKind::Remote || entry.id.trim().is_empty() {
                continue;
            }
            let Some(name) = sanitize_device_name(&entry.name) else {
                continue;
            };
            entry.id = entry.id.trim().chars().take(64).collect();
            entry.name = name;
            clean.push(entry);
        }
        let remote_json = serde_json::to_string(&clean)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO device_preferences(
                   singleton, local_device_name, custom_local_name, remote_devices_json
                 ) VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(singleton) DO UPDATE SET
                   remote_devices_json = excluded.remote_devices_json",
                params![
                    existing.local_device_name,
                    i64::from(existing.custom_local_name),
                    remote_json
                ],
            )
            .db()?;
        Ok(DevicePreferences {
            remote_devices: clean,
            ..existing
        })
    }
}
