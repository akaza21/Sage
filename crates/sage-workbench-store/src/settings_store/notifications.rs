use rusqlite::{OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub(super) const TURN_EVENTS: &str = "notifications.turnEvents";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationPreference {
    #[default]
    Off,
    BackgroundTurns,
}

impl SettingsStore {
    pub fn notification_preference(&self) -> AppResult<NotificationPreference> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let value: Option<(String, i64)> = connection
            .query_row(
                "SELECT value, version FROM editor_settings WHERE key = ?1",
                [TURN_EVENTS],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()?;
        match value {
            None => Ok(NotificationPreference::Off),
            Some((value, 1)) => serde_json::from_str(&value)
                .map_err(|_| AppError::InvalidRequest("invalid notification preference".into())),
            Some(_) => Err(AppError::InvalidRequest(
                "unsupported notification preference version".into(),
            )),
        }
    }

    pub fn set_notification_preference(
        &self,
        value: NotificationPreference,
    ) -> AppResult<NotificationPreference> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO editor_settings(key,value,version) VALUES (?1,?2,1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,version=excluded.version",
                params![
                    TURN_EVENTS,
                    match value {
                        NotificationPreference::Off => "\"off\"",
                        NotificationPreference::BackgroundTurns => "\"backgroundTurns\"",
                    }
                ],
            )
            .db()?;
        Ok(value)
    }
}
