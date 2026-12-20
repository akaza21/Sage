use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::{MAX_COLUMNS, MAX_SCHEMA_OBJECTS, MAX_SCHEMA_VERSION, SchemaClass, invalid, limit};

/// Admit Sage's INTEGER rowid alias before MAX or the classifier's ordered
/// LIMIT. Other primary keys can have an ordering that does not match the
/// version column, forcing a scan even though they are indexed.
pub(super) fn reject_newer_history(connection: &Connection) -> AppResult<()> {
    admit_history_index(connection)?;
    let newest: Option<i64> = connection
        .query_row(
            "SELECT MAX(version COLLATE BINARY) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .db()?;
    if let Some(stored_version) = newest {
        reject_version(stored_version)?;
    }
    Ok(())
}

fn admit_history_index(connection: &Connection) -> AppResult<()> {
    let ordinary_table: bool = connection
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM pragma_table_list
           WHERE schema='main' AND name='schema_migrations' AND type='table' AND wr=0
         )",
            [],
            |row| row.get(0),
        )
        .db()?;
    if !ordinary_table {
        return limit("migration history requires an ordinary rowid table");
    }
    let mut statement = connection
        .prepare("SELECT name, type, pk FROM pragma_table_xinfo('schema_migrations') LIMIT ?1")
        .db()?;
    let mut rows = statement.query([MAX_COLUMNS as i64 + 1]).db()?;
    let mut columns = 0;
    let mut version_key = false;
    while let Some(row) = rows.next().db()? {
        columns += 1;
        if columns > MAX_COLUMNS {
            return limit("migration history exceeds the 128-column bound");
        }
        let primary_key: i64 = row.get(2).db()?;
        if primary_key == 0 {
            continue;
        }
        let name: String = row.get(0).db()?;
        let declared_type: String = row.get(1).db()?;
        if primary_key != 1
            || !name.eq_ignore_ascii_case("version")
            || !declared_type.eq_ignore_ascii_case("INTEGER")
        {
            return limit("migration history requires a sole INTEGER primary key on version");
        }
        version_key = true;
    }
    if !version_key {
        return limit("migration history requires an indexed INTEGER primary key on version");
    }
    // An INTEGER primary key with no separate primary-key index aliases the
    // rowid. In particular this excludes SQLite's inline PRIMARY KEY DESC
    // exception. Bound metadata inspection as well as history inspection.
    let (indexes, separate_primary): (i64, bool) = connection
        .query_row(
            "SELECT COUNT(*), COALESCE(MAX(origin='pk'), 0) FROM (
           SELECT origin FROM pragma_index_list('schema_migrations') LIMIT ?1
         )",
            [MAX_SCHEMA_OBJECTS as i64 + 1],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .db()?;
    if indexes > MAX_SCHEMA_OBJECTS as i64 || separate_primary {
        return limit("migration history requires version to alias the INTEGER rowid");
    }
    Ok(())
}

pub(super) fn reject_version(stored_version: i64) -> AppResult<()> {
    if stored_version > MAX_SCHEMA_VERSION as i64 {
        return Err(AppError::NewerProfile {
            stored_version,
            supported_version: MAX_SCHEMA_VERSION as u32,
        });
    }
    Ok(())
}

const FIRST_RANKED_VERSION: u32 = 5;

const RANKED_CHAIN: [SchemaClass; 38] = [
    SchemaClass::CurrentV5,
    SchemaClass::CurrentV6,
    SchemaClass::CurrentV7,
    SchemaClass::CurrentV8,
    SchemaClass::CurrentV9,
    SchemaClass::CurrentV10,
    SchemaClass::CurrentV11,
    SchemaClass::CurrentV12,
    SchemaClass::CurrentV13,
    SchemaClass::CurrentV14,
    SchemaClass::CurrentV15,
    SchemaClass::CurrentV16,
    SchemaClass::CurrentV17,
    SchemaClass::CurrentV18,
    SchemaClass::CurrentV19,
    SchemaClass::CurrentV20,
    SchemaClass::CurrentV21,
    SchemaClass::CurrentV22,
    SchemaClass::CurrentV23,
    SchemaClass::CurrentResumeLink,
    SchemaClass::CurrentTitleSource,
    SchemaClass::CurrentSessionFactsTurnIndex,
    SchemaClass::CurrentOperationTerminalIndex,
    SchemaClass::CurrentTurnUndoIntentIndexes,
    SchemaClass::CurrentImportedHistory,
    SchemaClass::CurrentSessionCapabilities,
    SchemaClass::CurrentChildThreadStates,
    SchemaClass::CurrentPrivateProjects,
    SchemaClass::CurrentSignInEvidenceIndexes,
    SchemaClass::CurrentAgentFileWrites,
    SchemaClass::CurrentCatalogCapabilities,
    SchemaClass::CurrentTurnUsageLimitReset,
    SchemaClass::CurrentDelegationAndLimits,
    SchemaClass::CurrentItemUpdatedIndex,
    SchemaClass::CurrentTurnAppClosedReason,
    SchemaClass::CurrentChatProjectMoveGuard,
    SchemaClass::CurrentForkRebindIdentityGuard,
    SchemaClass::CurrentDelegationDelivery,
];

impl SchemaClass {
    pub(in crate::migration) fn at_version(version: u32) -> Option<Self> {
        let index = version.checked_sub(FIRST_RANKED_VERSION)?;
        RANKED_CHAIN.get(usize::try_from(index).ok()?).copied()
    }

    fn rank(self) -> Option<usize> {
        let rung = match self {
            Self::CurrentV10LegacySessionEvents => Self::CurrentV10,
            class => class,
        };
        RANKED_CHAIN.iter().position(|class| *class == rung)
    }

    pub(in crate::migration) fn predecessor(self) -> Option<Self> {
        RANKED_CHAIN.get(self.rank()?.checked_sub(1)?).copied()
    }

    pub(in crate::migration) fn has_reached(self, target: SchemaClass) -> bool {
        match (self.rank(), target.rank()) {
            (Some(current), Some(target)) => current >= target,
            _ => false,
        }
    }
}

pub(super) fn class_for_version(version: u32) -> AppResult<SchemaClass> {
    Ok(match version {
        1 => SchemaClass::LegacyV1,
        2 => SchemaClass::LegacyV2,
        3 => SchemaClass::LegacyV3,
        4 => SchemaClass::LegacyV4,
        version => match SchemaClass::at_version(version) {
            Some(class) => class,
            None => return invalid("Sage schema version is above the supported maximum"),
        },
    })
}
