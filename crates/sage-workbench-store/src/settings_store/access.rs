use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use sage_acp_protocol::access_mode::SessionAccessMode;

pub type SessionAccessModes = BTreeMap<String, SessionAccessMode>;

macro_rules! default_modes {
    () => {
        "'readOnly','ask','workspaceWrite','acceptEdits','plan','auto'"
    };
}
const DEFAULT_MODES: &str = default_modes!();
const BINDING_ACCESS_MODES: &str = concat!(
    "CREATE TABLE binding_access_modes (binding_id TEXT PRIMARY KEY CHECK(length(binding_id) BETWEEN 1 AND 128), mode TEXT NOT NULL CHECK(mode IN (",
    default_modes!(),
    "))) STRICT;"
);

pub(super) fn migrate(connection: &rusqlite::Connection) -> AppResult<()> {
    let existing: Option<String> = connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='binding_access_modes'",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    match existing {
        None => connection.execute_batch(BINDING_ACCESS_MODES).db()?,
        Some(sql) if sql == BINDING_ACCESS_MODES.trim_end_matches(';') => {}

        Some(_) => connection
            .execute_batch(&format!(
                "ALTER TABLE binding_access_modes RENAME TO binding_access_modes_previous;
             {BINDING_ACCESS_MODES}
             INSERT INTO binding_access_modes(binding_id,mode)
               SELECT binding_id,mode FROM binding_access_modes_previous
               WHERE mode IN ({DEFAULT_MODES});
             DROP TABLE binding_access_modes_previous;"
            ))
            .db()?,
    }
    connection
        .execute_batch(
            "INSERT OR IGNORE INTO binding_access_modes(binding_id,mode)
               SELECT 'claude-code-sdk',mode FROM binding_access_modes
               WHERE binding_id='claude-agent-acp';
             DELETE FROM binding_access_modes WHERE binding_id='claude-agent-acp';",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn session_access_modes(&self) -> AppResult<SessionAccessModes> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if migration_pending(&connection)? {
            return Err(AppError::InvalidRequest(
                "Access preferences must be restored before sending.".into(),
            ));
        }
        read_modes(&connection)
    }

    pub fn migrate_session_access_modes(
        &self,
        restored_binding: Option<&str>,
    ) -> AppResult<SessionAccessModes> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        if let Some(binding) = restored_binding {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO binding_access_modes(binding_id,mode)
                SELECT ?1,mode FROM session_access_mode WHERE singleton=1",
                    [binding],
                )
                .db()?;
        }
        transaction
            .execute("DELETE FROM session_access_mode WHERE singleton=1", [])
            .db()?;
        let modes = read_modes(&transaction)?;
        transaction.commit().db()?;
        Ok(modes)
    }

    pub fn set_session_access_modes(
        &self,
        modes: &SessionAccessModes,
    ) -> AppResult<SessionAccessModes> {
        validate(modes)?;
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute("DELETE FROM binding_access_modes", [])
            .db()?;
        for (binding, mode) in modes {
            let mode = serde_json::to_value(mode).expect("access mode serializes");
            transaction
                .execute(
                    "INSERT INTO binding_access_modes(binding_id,mode) VALUES (?1,?2)",
                    params![binding, mode.as_str()],
                )
                .db()?;
        }
        transaction.commit().db()?;
        Ok(modes.clone())
    }

    pub fn pending_access_migration(&self) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        migration_pending(&connection)
    }
}

fn migration_pending(connection: &rusqlite::Connection) -> AppResult<bool> {
    Ok(connection
        .query_row(
            "SELECT singleton FROM session_access_mode WHERE singleton=1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .db()?
        .is_some())
}

fn read_modes(connection: &rusqlite::Connection) -> AppResult<SessionAccessModes> {
    let mut statement = connection
        .prepare("SELECT binding_id,mode FROM binding_access_modes ORDER BY binding_id LIMIT 9")
        .db()?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .db()?;
    let mut modes = BTreeMap::new();
    for row in rows {
        let (binding, mode) = row.db()?;

        match serde_json::from_value::<SessionAccessMode>(serde_json::Value::String(mode)) {
            Ok(mode) if mode.is_default_eligible() => {
                modes.insert(binding, mode);
            }
            _ => tracing::warn!(
                binding_id = binding.as_str(),
                "Unknown stored access default; using the binding's fallback"
            ),
        }
    }
    validate(&modes)?;
    Ok(modes)
}

fn validate(modes: &SessionAccessModes) -> AppResult<()> {
    if modes.values().any(|mode| !mode.is_default_eligible()) {
        return Err(AppError::InvalidRequest(
            "Full access applies to one chat and can't be saved as a default.".into(),
        ));
    }
    if modes.len() > 8
        || modes
            .keys()
            .any(|binding| binding.is_empty() || binding.len() > 128)
    {
        return Err(AppError::InvalidRequest(
            "Access preferences exceed their binding limit.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::access_mode::SessionAccessMode::{
        AcceptEdits, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite,
    };
    use sage_test_support::TestTempDir;

    #[test]
    fn full_access_is_never_a_stored_default() {
        let store = SettingsStore::in_memory().unwrap();
        let modes = BTreeMap::from([("claude-agent-acp".into(), FullAccess)]);
        assert!(store.set_session_access_modes(&modes).is_err());
        let inserted = store.0.lock().unwrap().execute(
            "INSERT INTO binding_access_modes VALUES ('claude-agent-acp','fullAccess')",
            [],
        );
        assert!(inserted.is_err());
        assert!(store.session_access_modes().unwrap().is_empty());
        let modes = BTreeMap::from([("claude-code-sdk".into(), Auto), ("other".into(), Plan)]);
        assert_eq!(store.set_session_access_modes(&modes).unwrap(), modes);
    }

    #[test]
    fn stored_defaults_of_earlier_and_newer_builds_are_kept_or_fall_back() {
        let earliest = " CHECK(mode IN ('readOnly','ask','workspaceWrite'))";
        let without_auto =
            " CHECK(mode IN ('readOnly','ask','workspaceWrite','acceptEdits','plan'))";
        for (check, extra) in [
            (earliest, ""),
            (without_auto, ""),
            ("", ",('claude-code-sdk','futureMode')"),
        ] {
            let directory = TestTempDir::new("sage-access");
            let path = directory.join("settings.sqlite");
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(&format!(
                    "CREATE TABLE binding_access_modes
                       (binding_id TEXT PRIMARY KEY, mode TEXT NOT NULL{check}) STRICT;
                     INSERT INTO binding_access_modes
                       VALUES ('codex-app-server','workspaceWrite'){extra};"
                ))
                .unwrap();
            let store = SettingsStore::open(&path).unwrap();
            let mut modes = BTreeMap::from([("codex-app-server".into(), WorkspaceWrite)]);
            assert_eq!(store.session_access_modes().unwrap(), modes, "{check}");

            modes.insert("claude-code-sdk".into(), Auto);
            store.set_session_access_modes(&modes).unwrap();
            drop(store);
            let store = SettingsStore::open(&path).unwrap();
            assert_eq!(store.session_access_modes().unwrap(), modes, "{check}");
        }
    }

    #[test]
    fn legacy_claude_acp_access_default_migrates_to_claude_sdk_on_open() {
        let directory = TestTempDir::new("sage-access");
        let path = directory.join("settings.sqlite");
        SettingsStore::open(&path)
            .unwrap()
            .set_session_access_modes(&BTreeMap::from([("claude-agent-acp".into(), AcceptEdits)]))
            .unwrap();
        assert_eq!(
            SettingsStore::open(&path)
                .unwrap()
                .session_access_modes()
                .unwrap(),
            BTreeMap::from([("claude-code-sdk".into(), AcceptEdits)])
        );
    }

    #[test]
    fn a_legacy_global_choice_goes_once_to_its_own_binding_without_escalation() {
        for (scoped, legacy, binding, expected) in [
            (None, "workspaceWrite", "codex-app-server", WorkspaceWrite),
            (None, "readOnly", "claude-code-sdk", ReadOnly),
            (
                Some(ReadOnly),
                "workspaceWrite",
                "codex-app-server",
                ReadOnly,
            ),
        ] {
            let store = SettingsStore::in_memory().unwrap();
            if let Some(mode) = scoped {
                let modes = BTreeMap::from([(binding.into(), mode)]);
                store.set_session_access_modes(&modes).unwrap();
            }
            store
                .0
                .lock()
                .unwrap()
                .execute("INSERT INTO session_access_mode VALUES (1,?1)", [legacy])
                .unwrap();
            assert!(store.pending_access_migration().unwrap());
            assert!(store.session_access_modes().is_err());
            for claimant in [binding, "other-binding"] {
                assert_eq!(
                    store.migrate_session_access_modes(Some(claimant)).unwrap(),
                    BTreeMap::from([(binding.into(), expected)]),
                    "{legacy} claimed by {claimant}"
                );
                assert!(!store.pending_access_migration().unwrap());
            }
        }
    }
}
