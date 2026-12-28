use rusqlite::{Connection, params};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::{AppResult, refuse};
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::chat_access::{mode_text, read_mode};
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "new_chat_defaults",
    columns: &["harness_id", "model_id", "effort"],
};

pub(super) const MAX_NEW_CHAT_DEFAULT_BYTES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewChatDefaults {
    #[serde(default)]
    pub harness_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS new_chat_defaults (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           harness_id TEXT NOT NULL
             CHECK (length(CAST(harness_id AS BLOB)) BETWEEN 1 AND 256),
           model_id TEXT
             CHECK (model_id IS NULL OR length(CAST(model_id AS BLOB)) BETWEEN 1 AND 256),
           effort TEXT
             CHECK (effort IS NULL OR length(CAST(effort AS BLOB)) BETWEEN 1 AND 256)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS new_chat_access (
           harness_id TEXT PRIMARY KEY,
           mode TEXT NOT NULL
         ) STRICT;",
    )
}

fn admitted_value(field: &str, value: Option<&str>) -> AppResult<()> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_empty()
        || value.len() > MAX_NEW_CHAT_DEFAULT_BYTES
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return refuse(format!(
            "new chat default {field} is not a valid identifier"
        ));
    }
    Ok(())
}

pub(super) fn admitted_new_chat_defaults(value: &NewChatDefaults) -> AppResult<()> {
    admitted_value("harness", value.harness_id.as_deref())?;
    admitted_value("model", value.model_id.as_deref())?;
    admitted_value("effort", value.effort.as_deref())?;
    if value.harness_id.is_none() && (value.model_id.is_some() || value.effort.is_some()) {
        return refuse("a new chat default model or effort needs its harness");
    }
    Ok(())
}

impl SettingsStore {
    pub fn new_chat_defaults(&self) -> AppResult<NewChatDefaults> {
        let stored = ROW.read(&self.lock(), |row| {
            Ok(NewChatDefaults {
                harness_id: row.get(0)?,
                model_id: row.get(1)?,
                effort: row.get(2)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_new_chat_defaults(&self, value: NewChatDefaults) -> AppResult<NewChatDefaults> {
        admitted_new_chat_defaults(&value)?;
        let connection = self.lock();
        if value.harness_id.is_none() {
            connection.run("DELETE FROM new_chat_defaults WHERE singleton = 1", [])?;
        } else {
            let values = params![value.harness_id, value.model_id, value.effort];
            ROW.save(&connection, values)?;
        }
        Ok(value)
    }

    pub fn new_chat_access(&self, harness_id: &str) -> AppResult<Option<SessionAccessMode>> {
        let text: Option<String> = self.lock().maybe(
            "SELECT mode FROM new_chat_access WHERE harness_id=?1",
            [harness_id],
            |row| row.get(0),
        )?;
        Ok(text.and_then(|text| read_mode(harness_id, &text)))
    }

    pub fn set_new_chat_access(&self, harness_id: &str, mode: SessionAccessMode) -> AppResult<()> {
        admitted_value("harness", Some(harness_id))?;
        self.lock().run(
            "INSERT INTO new_chat_access(harness_id,mode) VALUES (?1,?2)
             ON CONFLICT(harness_id) DO UPDATE SET mode=excluded.mode",
            params![harness_id, mode_text(mode)],
        )?;
        Ok(())
    }
}
