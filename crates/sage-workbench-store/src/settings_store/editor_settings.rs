use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, OnceLock},
};

use rusqlite::{Connection, Params, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;
use serde::Serialize;
use serde_json::Value;

use super::SettingsStore;
use super::notifications::TURN_EVENTS;
use sage_workspace::path_glob::{MAX_GLOBS, valid_path_glob};

mod specs;
pub(super) use specs::EDITOR_SETTINGS;

const ROW_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingValue {
    Bool(bool),
    Int(i64),
    Text(&'static str),
    Globs(&'static [&'static str]),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EditorValue {
    Bool(bool),
    Int(i64),
    Text(&'static str),
    Globs(Vec<String>),
}

impl From<SettingValue> for EditorValue {
    fn from(value: SettingValue) -> Self {
        match value {
            SettingValue::Bool(value) => Self::Bool(value),
            SettingValue::Int(value) => Self::Int(value),
            SettingValue::Text(value) => Self::Text(value),
            SettingValue::Globs(patterns) => {
                Self::Globs(patterns.iter().map(|pattern| (*pattern).into()).collect())
            }
        }
    }
}

impl PartialEq<SettingValue> for EditorValue {
    fn eq(&self, other: &SettingValue) -> bool {
        match (self, other) {
            (Self::Bool(left), SettingValue::Bool(right)) => left == right,
            (Self::Int(left), SettingValue::Int(right)) => left == right,
            (Self::Text(left), SettingValue::Text(right)) => left == right,
            (Self::Globs(left), SettingValue::Globs(right)) => left == right,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum SettingKind {
    Bool,

    Int {
        min: i64,
        max: i64,
        choices: &'static [i64],
    },
    Choice {
        choices: &'static [&'static str],
    },

    Globs,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SettingSpec {
    pub key: &'static str,
    pub kind: SettingKind,
    pub default: SettingValue,
}

pub type EditorSettings = BTreeMap<&'static str, EditorValue>;

fn spec(key: &str) -> Option<&'static SettingSpec> {
    EDITOR_SETTINGS.iter().find(|spec| spec.key == key)
}

pub fn default_editor_settings() -> EditorSettings {
    EDITOR_SETTINGS
        .iter()
        .map(|spec| (spec.key, spec.default.into()))
        .collect()
}

fn admit(spec: &SettingSpec, value: &Value) -> Option<EditorValue> {
    match spec.kind {
        SettingKind::Bool => value.as_bool().map(EditorValue::Bool),
        SettingKind::Choice { choices } => value
            .as_bool()
            .map(|on| if on { "on" } else { "off" })
            .or_else(|| value.as_str())
            .and_then(|name| choices.iter().find(|choice| **choice == name))
            .map(|choice| EditorValue::Text(choice)),
        SettingKind::Globs => admit_globs(value).map(EditorValue::Globs),
        SettingKind::Int { min, max, choices } => safe_integer(value).map(|number| {
            let clamped = number.clamp(min, max);
            EditorValue::Int(
                choices
                    .iter()
                    .copied()
                    .min_by_key(|choice| ((choice - clamped).abs(), *choice))
                    .unwrap_or(clamped),
            )
        }),
    }
}

fn admit_globs(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array().filter(|items| items.len() <= MAX_GLOBS)?;
    let mut patterns: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let pattern = item.as_str().filter(|pattern| valid_path_glob(pattern))?;
        if !patterns.iter().any(|kept| kept == pattern) {
            patterns.push(pattern.to_owned());
        }
    }
    Some(patterns)
}

fn safe_integer(value: &Value) -> Option<i64> {
    const MAX_SAFE: i64 = (1 << 53) - 1;
    let number = value.as_i64().or_else(|| {
        value
            .as_f64()
            .filter(|number| number.fract() == 0.0 && number.abs() <= MAX_SAFE as f64)
            .map(|number| number as i64)
    })?;
    (number.abs() <= MAX_SAFE).then_some(number)
}

fn note_once(problem: &'static str, key: &str) {
    static NOTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let first = NOTED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(format!("{problem}:{key}"));
    if first {
        tracing::warn!(key, "editor setting ignored: {problem}");
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS editor_settings (
           key TEXT PRIMARY KEY CHECK (length(key) BETWEEN 1 AND 128),
           value TEXT NOT NULL CHECK (json_valid(value)),
           version INTEGER NOT NULL CHECK (version >= 1)
         ) STRICT;",
    )?;
    let empty: bool = connection.one(
        "SELECT NOT EXISTS (SELECT 1 FROM editor_settings)",
        [],
        |row| row.get(0),
    )?;
    if !empty {
        return Ok(());
    }
    let has_legacy: bool = connection.one(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='editor_appearance')",
        [],
        |row| row.get(0),
    )?;
    if !has_legacy {
        return Ok(());
    }
    let legacy = connection.maybe(
        "SELECT font_size, tab_size, word_wrap, line_numbers, show_whitespace
             FROM editor_appearance WHERE singleton = 1",
        [],
        |row| {
            Ok([
                ("editor.fontSize", Value::from(row.get::<_, i64>(0)?)),
                ("editor.tabSize", Value::from(row.get::<_, i64>(1)?)),
                ("editor.wordWrap", Value::from(row.get::<_, bool>(2)?)),
                ("editor.lineNumbers", Value::from(row.get::<_, bool>(3)?)),
                (
                    "editor.renderWhitespace",
                    Value::from(row.get::<_, bool>(4)?),
                ),
            ])
        },
    )?;
    for (key, value) in legacy.into_iter().flatten() {
        upsert(connection, key, &value)?;
    }
    Ok(())
}

pub(super) fn json(value: &EditorValue) -> Value {
    match value {
        EditorValue::Bool(value) => Value::from(*value),
        EditorValue::Int(value) => Value::from(*value),
        EditorValue::Text(value) => Value::from(*value),
        EditorValue::Globs(patterns) => Value::from(patterns.clone()),
    }
}

fn upsert(connection: &Connection, key: &str, value: &Value) -> AppResult<()> {
    connection.run(
        "INSERT INTO editor_settings(key, value, version) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, version = excluded.version",
        params![key, value.to_string(), ROW_VERSION],
    )?;
    Ok(())
}

pub(super) fn read(connection: &Connection) -> AppResult<EditorSettings> {
    let mut settings = default_editor_settings();
    let rows = "SELECT key, value FROM editor_settings WHERE key <> ?1";
    read_rows(connection, rows, [TURN_EVENTS], &mut settings)?;
    Ok(settings)
}

pub(super) fn read_rows(
    connection: &Connection,
    query: &str,
    params: impl Params,
    settings: &mut EditorSettings,
) -> AppResult<()> {
    let mut statement = connection.prepare(query).db()?;
    let rows = statement
        .query_map(params, |row| <(String, String)>::try_from(row))
        .db()?;
    for row in rows {
        let (key, raw) = row.db()?;
        admit_stored_row(&key, &raw, settings);
    }
    Ok(())
}

pub(super) fn admit_stored_row(key: &str, raw: &str, settings: &mut EditorSettings) {
    let Some(spec) = spec(key) else {
        note_once("unknown key", key);
        return;
    };
    match serde_json::from_str(raw)
        .ok()
        .and_then(|value| admit(spec, &value))
    {
        Some(value) => {
            settings.insert(spec.key, value);
        }
        None => note_once("stored value has the wrong type", key),
    }
}

pub(super) fn admit_change(
    key: &str,
    value: &Value,
) -> AppResult<Option<(&'static str, EditorValue)>> {
    let Some(spec) = spec(key) else {
        note_once("unknown key", key);
        return Ok(None);
    };
    let value = admit(spec, value).ok_or_else(|| {
        let patterns = value.as_array().into_iter().flatten();
        let mut patterns = patterns.filter_map(Value::as_str);
        AppError::InvalidRequest(match patterns.find(|glob| !valid_path_glob(glob)) {
            Some(glob) => format!("“{glob}” is not a pattern for files or folders"),
            None => format!("editor setting {key} has the wrong type"),
        })
    })?;
    Ok(Some((spec.key, value)))
}

impl SettingsStore {
    pub fn admit_editor_setting(
        &self,
        key: &str,
        value: &Value,
    ) -> AppResult<Option<(&'static str, EditorValue)>> {
        admit_change(key, value)
    }

    pub fn editor_settings(&self) -> AppResult<EditorSettings> {
        read(&self.read_connection())
    }

    pub fn lsp_activation_mode(&self, project_id: Option<&str>) -> &'static str {
        let settings = match project_id {
            Some(pid) => self.editor_settings_in(pid),
            None => self.editor_settings(),
        };
        match settings
            .ok()
            .and_then(|map| map.get("editor.lsp.mode").cloned())
        {
            Some(EditorValue::Text(mode)) => mode,
            _ => "onDemand",
        }
    }

    pub fn set_editor_settings(
        &self,
        changes: &BTreeMap<String, Value>,
    ) -> AppResult<EditorSettings> {
        let mut admitted = Vec::new();
        for (key, value) in changes {
            admitted.extend(admit_change(key, value)?);
        }
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        for (key, value) in admitted {
            upsert(&transaction, key, &json(&value))?;
        }
        transaction.commit().db()?;
        read(&connection)
    }
}
