//! The ordered in-place schema chain from v18 on and the shared transaction
//! every additive step commits through.
//!
//! Each step keeps its own version number, SQL file, predecessor check and
//! wording; only the bookkeeping lives here.
use rusqlite::{Connection, TransactionBehavior};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::error::SqliteResultExt;

use super::fingerprint::SchemaClass;

/// Every schema from v18 on, oldest first. Each later schema only adds to the
/// one before it, so a database at any entry has every earlier step applied.
const IN_PLACE_CHAIN: [SchemaClass; 20] = [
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
];

impl SchemaClass {
    fn in_place_rank(self) -> Option<usize> {
        IN_PLACE_CHAIN.iter().position(|class| *class == self)
    }

    /// Whether this schema is `target` or any later in-place schema. Schemas
    /// before v18 never reach an in-place target.
    pub(super) fn has_reached(self, target: SchemaClass) -> bool {
        match (self.in_place_rank(), target.in_place_rank()) {
            (Some(current), Some(target)) => current >= target,
            _ => false,
        }
    }
}

/// Runs one additive migration and records `version` in one immediate
/// transaction, so a failure leaves the previous schema untouched.
pub(super) fn apply_step(connection: &mut Connection, version: u32, sql: &str) -> AppResult<()> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    transaction.execute_batch(sql).db()?;
    transaction
        .execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (?1,?2)",
            rusqlite::params![version, now_millis()],
        )
        .db()?;
    transaction
        .pragma_update(None, "user_version", version)
        .db()?;
    transaction.commit().db()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::migration::fingerprint;

    #[test]
    fn the_chain_is_strictly_ordered_and_ends_at_the_current_schema() {
        assert_eq!(
            IN_PLACE_CHAIN.last(),
            Some(&fingerprint::CURRENT_SCHEMA_CLASS)
        );
        for (index, class) in IN_PLACE_CHAIN.iter().enumerate() {
            assert_eq!(class.in_place_rank(), Some(index), "{class:?} repeats");
            for later in &IN_PLACE_CHAIN[index..] {
                assert!(later.has_reached(*class));
            }
            for earlier in &IN_PLACE_CHAIN[..index] {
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
            assert!(!SchemaClass::CurrentDelegationAndLimits.has_reached(class));
        }
    }

    #[test]
    fn a_failed_step_leaves_no_version_and_a_good_step_records_it_once() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER);",
            )
            .unwrap();
        assert!(apply_step(&mut connection, 99, "CREATE TABLE t(a); CREATE TABLE t(a);").is_err());
        let version = |connection: &Connection| {
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap()
        };
        assert_eq!(version(&connection), 0);
        apply_step(&mut connection, 99, "CREATE TABLE t(a);").unwrap();
        assert_eq!(version(&connection), 99);
        let recorded: i64 = connection
            .query_row(
                "SELECT count(*) FROM schema_migrations WHERE version = 99",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recorded, 1);
    }
}
