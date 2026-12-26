//! The live overlay is never journaled; this table keeps only the value the
//! harness last confirmed for each mode or option, so a resumed runtime can
//! reapply it.
use rusqlite::{Connection, OptionalExtension, params};

use sage_acp_protocol::contract::{BoundedVec, SageAgentSessionId};
use sage_acp_protocol::session_config::{
    ConfigId, ConfigKind, ConfigMutation, ConfigValue, SessionConfig,
};
use sage_core::{
    error::AppResult,
    limits::{LIMITS, SESSION_CONFIG_CHOICE_BYTES, SESSION_CONFIG_CHOICES_PER_SESSION},
};
use sage_db::{database::Database, error::SqliteResultExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredSessionConfig {
    pub sage_agent_session_id: SageAgentSessionId,
    pub awaiting: Awaiting,
    #[serde(flatten)]
    pub config: SessionConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Awaiting {
    /// No runtime: the choices are reapplied when the chat resumes.
    Resume,
    /// A live runtime that has not reported its config yet: the choices are
    /// reapplied once it does.
    Report,
    /// The chat has no head: the session the next send starts on the same
    /// binding and model takes the choices over, and reapplies them.
    Start,
}

const MODE_KIND: &str = "mode";
const OPTION_KIND: &str = "option";
/// The mode has no config ID of its own; its row uses this fixed key.
const MODE_KEY: &str = "mode";

fn columns(choice: &ConfigMutation) -> (&'static str, &str, ConfigValue) {
    match choice {
        ConfigMutation::Mode(mode) => (
            MODE_KIND,
            MODE_KEY,
            ConfigValue::Select {
                value: mode.clone(),
            },
        ),
        ConfigMutation::Option { config_id, value } => {
            (OPTION_KIND, config_id.as_str(), value.clone())
        }
    }
}

fn from_columns(kind: &str, config_id: String, value_json: &str) -> Option<ConfigMutation> {
    let value: ConfigValue = serde_json::from_str(value_json).ok()?;
    Some(match (kind, value) {
        (MODE_KIND, ConfigValue::Select { value }) => ConfigMutation::Mode(value),
        (OPTION_KIND, value) => ConfigMutation::Option {
            config_id: ConfigId::new("configId", config_id).ok()?,
            value,
        },
        _ => return None,
    })
}

/// A new option beyond the per-session cap, or an oversized value, is not
/// stored. Returns whether a row was written.
pub fn record(
    connection: &Connection,
    session: &SageAgentSessionId,
    choice: &ConfigMutation,
    now_millis: i64,
) -> rusqlite::Result<bool> {
    let (kind, config_id, value) = columns(choice);
    let value_json = value.wire().to_string();
    if value_json.len() > SESSION_CONFIG_CHOICE_BYTES {
        return Ok(false);
    }
    let written = connection.execute(
        "INSERT INTO acp_session_config_choices(session_id,kind,config_id,value_json,updated_at)
         SELECT ?1,?2,?3,?4,?5
         WHERE (SELECT COUNT(*) FROM acp_session_config_choices
                WHERE session_id=?1 AND NOT (kind=?2 AND config_id=?3)) < ?6
         ON CONFLICT(session_id,kind,config_id)
         DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at",
        params![
            session.as_str(),
            kind,
            config_id,
            value_json,
            now_millis,
            SESSION_CONFIG_CHOICES_PER_SESSION as i64
        ],
    )?;
    Ok(written > 0)
}

/// Runs in the caller's transaction.
pub(crate) fn copy(
    connection: &Connection,
    from: &SageAgentSessionId,
    to: &SageAgentSessionId,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO acp_session_config_choices(session_id,kind,config_id,value_json,updated_at)
         SELECT ?2,kind,config_id,value_json,updated_at FROM acp_session_config_choices
         WHERE session_id=?1 ORDER BY updated_at LIMIT ?3",
        params![
            from.as_str(),
            to.as_str(),
            SESSION_CONFIG_CHOICES_PER_SESSION as i64
        ],
    )?;
    connection.execute(
        "INSERT INTO acp_session_config_snapshots(session_id,config_json,updated_at)
         SELECT ?2,config_json,updated_at FROM acp_session_config_snapshots WHERE session_id=?1",
        params![from.as_str(), to.as_str()],
    )?;
    Ok(())
}

/// A config past the live bound is not stored.
pub fn save_snapshot(
    database: &Database,
    session: &SageAgentSessionId,
    config: &SessionConfig,
    now_millis: i64,
) -> AppResult<()> {
    let connection = database.write_connection()?;
    write_snapshot(&connection, session, config, now_millis, true).db()
}

pub(crate) fn write_snapshot(
    connection: &Connection,
    session: &SageAgentSessionId,
    config: &SessionConfig,
    now_millis: i64,
    replace: bool,
) -> rusqlite::Result<()> {
    let Ok(config_json) = serde_json::to_string(config) else {
        return Ok(());
    };
    if config_json.len() > LIMITS.wire.models_or_config_bytes as usize {
        return Ok(());
    }
    let sql = if replace {
        "INSERT INTO acp_session_config_snapshots(session_id,config_json,updated_at)
         VALUES(?1,?2,?3)
         ON CONFLICT(session_id) DO UPDATE SET
           config_json=excluded.config_json,updated_at=excluded.updated_at"
    } else {
        "INSERT INTO acp_session_config_snapshots(session_id,config_json,updated_at)
         VALUES(?1,?2,?3) ON CONFLICT(session_id) DO NOTHING"
    };
    connection.execute(sql, params![session.as_str(), config_json, now_millis])?;
    Ok(())
}

/// A stored choice the
/// snapshot does not offer is left out (the restore falls back for it); with
/// no snapshot, each stored option shows only its own value. `None` when
/// nothing is stored.
pub fn restored(
    database: &Database,
    session: &SageAgentSessionId,
) -> AppResult<Option<SessionConfig>> {
    let connection = database.read_connection();
    let snapshot = connection
        .query_row(
            "SELECT config_json FROM acp_session_config_snapshots WHERE session_id=?1",
            [session.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .db()?
        .and_then(|json| serde_json::from_str::<SessionConfig>(&json).ok())
        .filter(|config| config.validate().is_ok());
    with_stored(&connection, session, snapshot).db()
}

/// Only the stored choices, each shown with its own value: the smaller view
/// a page shows when the full snapshot does not fit its budget.
pub fn stored_only(
    database: &Database,
    session: &SageAgentSessionId,
) -> AppResult<Option<SessionConfig>> {
    with_stored(&database.read_connection(), session, None).db()
}

fn with_stored(
    connection: &Connection,
    session: &SageAgentSessionId,
    snapshot: Option<SessionConfig>,
) -> rusqlite::Result<Option<SessionConfig>> {
    let stored = load(connection, session)?;
    if snapshot.is_none() && stored.is_empty() {
        return Ok(None);
    }
    let mut config = snapshot.unwrap_or_default();
    for choice in &stored {
        apply(&mut config, choice);
    }
    Ok(Some(config))
}

pub fn get(
    database: &Database,
    session: &SageAgentSessionId,
    choice: &ConfigMutation,
) -> AppResult<Option<ConfigMutation>> {
    get_in(&database.connection(), session, choice).db()
}

pub(crate) fn get_in(
    connection: &Connection,
    session: &SageAgentSessionId,
    choice: &ConfigMutation,
) -> rusqlite::Result<Option<ConfigMutation>> {
    let (kind, config_id, _) = columns(choice);
    Ok(connection
        .query_row(
            "SELECT value_json FROM acp_session_config_choices
             WHERE session_id=?1 AND kind=?2 AND config_id=?3",
            params![session.as_str(), kind, config_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|value_json| from_columns(kind, config_id.to_owned(), &value_json)))
}

/// Compare-and-set: while `expected` is still the stored value of its mode
/// or option, stores `new` for it (`None` removes it), settles any notice
/// about it and sets `notice`, all in one transaction. A newer pick stored
/// meanwhile is left as it is. Returns whether `expected` was replaced.
pub fn replace_if_stored(
    database: &Database,
    session: &SageAgentSessionId,
    expected: &ConfigMutation,
    new: Option<&ConfigMutation>,
    notice: Option<&super::notices::SessionConfigNotice>,
    now_millis: i64,
) -> AppResult<bool> {
    let (kind, config_id, value) = columns(expected);
    let expected_json = value.wire().to_string();
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let replaced = match new.map(columns) {
        Some((new_kind, new_id, new_value)) => {
            if (new_kind, new_id) != (kind, config_id) {
                return Ok(false);
            }
            transaction
                .execute(
                    "UPDATE acp_session_config_choices SET value_json=?5,updated_at=?6
                     WHERE session_id=?1 AND kind=?2 AND config_id=?3 AND value_json=?4",
                    params![
                        session.as_str(),
                        kind,
                        config_id,
                        expected_json,
                        new_value.wire().to_string(),
                        now_millis
                    ],
                )
                .db()?
        }
        None => transaction
            .execute(
                "DELETE FROM acp_session_config_choices
                 WHERE session_id=?1 AND kind=?2 AND config_id=?3 AND value_json=?4",
                params![session.as_str(), kind, config_id, expected_json],
            )
            .db()?,
    } > 0;
    if replaced {
        super::notices::clear(&transaction, session, expected).db()?;
        if let Some(notice) = notice {
            super::notices::set(&transaction, session, notice, now_millis).db()?;
        }
    }
    transaction.commit().db()?;
    Ok(replaced)
}

/// An option `config` lacks is added with the stored value as its only
/// choice, so its label still shows.
fn apply(config: &mut SessionConfig, choice: &ConfigMutation) {
    match choice {
        ConfigMutation::Mode(mode) => {
            let _ = config.set_current_mode(mode.clone());
        }
        ConfigMutation::Option { config_id, value } => {
            let mut options = config.config_options.as_slice().to_vec();
            match options.iter_mut().find(|option| &option.id == config_id) {
                Some(option) => {
                    if config.validate_value(config_id.as_str(), value).is_err() {
                        return;
                    }
                    option.kind = match (&option.kind, value) {
                        (ConfigKind::Select { options, .. }, ConfigValue::Select { value }) => {
                            ConfigKind::Select {
                                current_value: value.clone(),
                                options: options.clone(),
                            }
                        }
                        (ConfigKind::Boolean { .. }, ConfigValue::Boolean { value }) => {
                            ConfigKind::Boolean {
                                current_value: *value,
                            }
                        }
                        _ => return,
                    };
                }
                None => {
                    let ConfigValue::Select { value } = value else {
                        return;
                    };
                    let Ok(name) =
                        sage_acp_protocol::session_config::Label::new("name", config_id.as_str())
                    else {
                        return;
                    };
                    let Ok(choice_name) =
                        sage_acp_protocol::session_config::Label::new("name", value.as_str())
                    else {
                        return;
                    };
                    let Ok(choices) = BoundedVec::new(
                        "options",
                        vec![sage_acp_protocol::session_config::Choice {
                            value: value.clone(),
                            name: choice_name,
                            description: None,
                        }],
                    ) else {
                        return;
                    };
                    options.push(sage_acp_protocol::session_config::ConfigOption {
                        id: config_id.clone(),
                        name,
                        description: None,
                        category: None,
                        default_value: None,
                        kind: ConfigKind::Select {
                            current_value: value.clone(),
                            options: sage_acp_protocol::session_config::Choices::Flat(choices),
                        },
                    });
                }
            }
            let mut candidate = config.clone();
            let Ok(options) =
                sage_acp_protocol::session_config::ConfigOptions::new("configOptions", options)
            else {
                return;
            };
            candidate.config_options = options;
            if candidate.validate().is_ok() {
                *config = candidate;
            }
        }
    }
}

/// The session's stored choices in the order they were confirmed. Restore
/// reorders them by what the live session says each option is. Rows this
/// build cannot decode are skipped.
pub fn load(
    connection: &Connection,
    session: &SageAgentSessionId,
) -> rusqlite::Result<Vec<ConfigMutation>> {
    let mut statement = connection.prepare(
        "SELECT kind,config_id,value_json FROM acp_session_config_choices
         WHERE session_id=?1 ORDER BY updated_at,kind,config_id LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![session.as_str(), SESSION_CONFIG_CHOICES_PER_SESSION as i64],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    let mut choices = Vec::new();
    for row in rows {
        let (kind, config_id, value_json) = row?;
        if let Some(choice) = from_columns(&kind, config_id, &value_json) {
            choices.push(choice);
        }
    }
    Ok(choices)
}
