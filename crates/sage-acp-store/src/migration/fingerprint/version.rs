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

const RANKED_CHAIN: [SchemaClass; 34] = [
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::{
        agent_file_writes, catalog_capabilities, child_thread_states, delegation_and_limits,
        fingerprint, imported_history, item_updated_index, operation_terminal_index,
        private_projects, session_capabilities, session_facts_turn_index, session_resume_link,
        sign_in_evidence_indexes, title_source, turn_undo_intent_indexes, turn_usage_limit_reset,
    };

    #[test]
    fn the_chain_is_strictly_ordered_and_ends_at_the_current_schema() {
        assert_eq!(
            RANKED_CHAIN.last(),
            Some(&fingerprint::CURRENT_SCHEMA_CLASS)
        );
        for (index, class) in RANKED_CHAIN.iter().enumerate() {
            assert_eq!(class.rank(), Some(index), "{class:?} repeats");
            for later in &RANKED_CHAIN[index..] {
                assert!(later.has_reached(*class));
            }
            for earlier in &RANKED_CHAIN[..index] {
                assert!(!earlier.has_reached(*class));
            }
        }
    }

    #[test]
    fn schemas_before_v18_never_reach_an_in_place_target() {
        for class in [
            SchemaClass::Fresh,
            SchemaClass::LegacyV4,
            SchemaClass::CurrentV10LegacySessionEvents,
            SchemaClass::CurrentV17,
        ] {
            assert!(!class.is_v18_or_later());
            assert!(!class.has_reached(SchemaClass::CurrentV18));
        }
        for unranked in [
            SchemaClass::Fresh,
            SchemaClass::LegacyV1,
            SchemaClass::LegacyV2,
            SchemaClass::LegacyV3,
            SchemaClass::LegacyV4,
        ] {
            assert!(!SchemaClass::CurrentDelegationAndLimits.has_reached(unranked));
            assert!(!unranked.has_reached(SchemaClass::CurrentV5));
            assert!(!unranked.has_reached(unranked));
        }
    }

    #[test]
    fn the_legacy_session_events_side_branch_ranks_with_v10() {
        let side = SchemaClass::CurrentV10LegacySessionEvents;
        assert!(side.has_reached(SchemaClass::CurrentV5));
        assert!(side.has_reached(SchemaClass::CurrentV10));
        assert!(side.has_reached(side));
        assert!(!side.has_reached(SchemaClass::CurrentV11));
        assert!(SchemaClass::CurrentV11.has_reached(side));
        assert!(SchemaClass::CurrentV10.has_reached(side));
        assert!(!SchemaClass::CurrentV9.has_reached(side));
        assert!(!side.is_legacy());
        assert!(side.requires_retained_backup());
    }

    #[test]
    fn every_ranked_class_sits_at_its_own_version() {
        let ranked = [
            (5, SchemaClass::CurrentV5),
            (6, SchemaClass::CurrentV6),
            (7, SchemaClass::CurrentV7),
            (8, SchemaClass::CurrentV8),
            (9, SchemaClass::CurrentV9),
            (10, SchemaClass::CurrentV10),
            (11, SchemaClass::CurrentV11),
            (12, SchemaClass::CurrentV12),
            (13, SchemaClass::CurrentV13),
            (14, SchemaClass::CurrentV14),
            (15, SchemaClass::CurrentV15),
            (16, SchemaClass::CurrentV16),
            (17, SchemaClass::CurrentV17),
            (18, SchemaClass::CurrentV18),
            (19, SchemaClass::CurrentV19),
            (20, SchemaClass::CurrentV20),
            (21, SchemaClass::CurrentV21),
            (22, SchemaClass::CurrentV22),
            (23, SchemaClass::CurrentV23),
            (session_resume_link::VERSION, SchemaClass::CurrentResumeLink),
            (title_source::VERSION, SchemaClass::CurrentTitleSource),
            (
                session_facts_turn_index::VERSION,
                SchemaClass::CurrentSessionFactsTurnIndex,
            ),
            (
                operation_terminal_index::VERSION,
                SchemaClass::CurrentOperationTerminalIndex,
            ),
            (
                turn_undo_intent_indexes::VERSION,
                SchemaClass::CurrentTurnUndoIntentIndexes,
            ),
            (
                imported_history::VERSION,
                SchemaClass::CurrentImportedHistory,
            ),
            (
                session_capabilities::VERSION,
                SchemaClass::CurrentSessionCapabilities,
            ),
            (
                child_thread_states::VERSION,
                SchemaClass::CurrentChildThreadStates,
            ),
            (
                private_projects::VERSION,
                SchemaClass::CurrentPrivateProjects,
            ),
            (
                sign_in_evidence_indexes::VERSION,
                SchemaClass::CurrentSignInEvidenceIndexes,
            ),
            (
                agent_file_writes::VERSION,
                SchemaClass::CurrentAgentFileWrites,
            ),
            (
                catalog_capabilities::VERSION,
                SchemaClass::CurrentCatalogCapabilities,
            ),
            (
                turn_usage_limit_reset::VERSION,
                SchemaClass::CurrentTurnUsageLimitReset,
            ),
            (
                delegation_and_limits::VERSION,
                SchemaClass::CurrentDelegationAndLimits,
            ),
            (
                item_updated_index::VERSION,
                SchemaClass::CurrentItemUpdatedIndex,
            ),
        ];
        assert_eq!(ranked.len(), RANKED_CHAIN.len());
        for (version, class) in ranked {
            assert_eq!(SchemaClass::at_version(version), Some(class));
            assert_eq!(class_for_version(version).unwrap(), class);
            assert_eq!(class.requires_retained_backup(), version < 18);
            assert_eq!(class.is_v18_or_later(), version >= 18);
        }
        assert!(!SchemaClass::Fresh.requires_retained_backup());
        for (version, class) in [
            (1, SchemaClass::LegacyV1),
            (2, SchemaClass::LegacyV2),
            (3, SchemaClass::LegacyV3),
            (4, SchemaClass::LegacyV4),
        ] {
            assert_eq!(SchemaClass::at_version(version), None);
            assert_eq!(class_for_version(version).unwrap(), class);
            assert!(class.requires_retained_backup());
        }
        for unsupported in [0, fingerprint::CURRENT_SCHEMA_VERSION + 1, u32::MAX] {
            assert_eq!(SchemaClass::at_version(unsupported), None);
            assert!(class_for_version(unsupported).is_err());
        }
    }
}
