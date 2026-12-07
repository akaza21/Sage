use rusqlite::{Connection, Transaction, TransactionBehavior};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::error::SqliteResultExt;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
};

pub(super) struct InPlaceStep {
    pub(super) target: SchemaClass,
    pub(super) version: u32,
    pub(super) sql: &'static str,
    pub(super) requires: &'static str,
    pub(super) reached: &'static str,
}

pub(super) fn immediate(
    connection: &mut Connection,
    body: impl FnOnce(&Transaction<'_>) -> AppResult<()>,
) -> AppResult<()> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    body(&transaction)?;
    transaction.commit().db()
}

pub(super) fn record_version(connection: &Connection, version: u32) -> AppResult<()> {
    connection
        .execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (?1,?2)",
            rusqlite::params![version, now_millis()],
        )
        .db()?;
    connection.pragma_update(None, "user_version", version).db()
}

pub(super) fn apply_step(connection: &mut Connection, version: u32, sql: &str) -> AppResult<()> {
    apply_step_with(connection, version, sql, |_| Ok(()))
}

pub(super) fn apply_step_with(
    connection: &mut Connection,
    version: u32,
    sql: &str,
    after_schema: impl FnOnce(&Transaction<'_>) -> AppResult<()>,
) -> AppResult<()> {
    immediate(connection, |transaction| {
        transaction.execute_batch(sql).db()?;
        after_schema(transaction)?;
        record_version(transaction, version)
    })
}

pub(super) fn apply_in_place(connection: &mut Connection, step: &InPlaceStep) -> AppResult<()> {
    apply_in_place_with(connection, step, |connection| {
        apply_step(connection, step.version, step.sql)
    })
}

pub(super) fn apply_in_place_with(
    connection: &mut Connection,
    step: &InPlaceStep,
    apply: impl FnOnce(&mut Connection) -> AppResult<()>,
) -> AppResult<()> {
    let schema = fingerprint::classify_connection(connection)?;
    if schema.has_reached(step.target) {
        return Ok(());
    }
    if step.target.predecessor() != Some(schema) {
        return invalid(step.requires);
    }
    apply(connection)?;
    if fingerprint::classify_connection(connection)? != step.target {
        return invalid(step.reached);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_core::error::AppError;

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

    #[test]
    fn a_failing_after_schema_hook_rolls_back_the_schema_and_its_version() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER);",
            )
            .unwrap();
        let mut observed = false;
        let failed = apply_step_with(
            &mut connection,
            7,
            "CREATE TABLE hooked(a);",
            |transaction| {
                observed = transaction
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='hooked')",
                        [],
                        |row| row.get(0),
                    )
                    .db()?;
                Err(AppError::InvalidRequest("hook refused".into()))
            },
        );
        assert!(observed, "the hook runs after the step's schema");
        assert!(
            matches!(failed, Err(AppError::InvalidRequest(message)) if message == "hook refused")
        );
        let (tables, versions, marker): (i64, i64, u32) = connection
            .query_row(
                "SELECT (SELECT count(*) FROM sqlite_schema WHERE name='hooked'),
                        (SELECT count(*) FROM schema_migrations),
                        (SELECT user_version FROM pragma_user_version)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((tables, versions, marker), (0, 0, 0));
        apply_step_with(&mut connection, 7, "CREATE TABLE hooked(a);", |_| Ok(())).unwrap();
        let marker: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marker, 7);
    }

    #[test]
    fn an_immediate_body_error_commits_nothing() {
        let mut connection = Connection::open_in_memory().unwrap();
        let failed = immediate(&mut connection, |transaction| {
            transaction.execute_batch("CREATE TABLE kept(a);").db()?;
            Err(AppError::InvalidRequest("abort".into()))
        });
        assert!(failed.is_err());
        let tables: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 0);
        immediate(&mut connection, |transaction| {
            transaction.execute_batch("CREATE TABLE kept(a);").db()
        })
        .unwrap();
        let tables: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 1);
    }

    #[test]
    fn an_in_place_step_refuses_a_source_that_is_not_its_exact_predecessor() {
        let mut connection = Connection::open_in_memory().unwrap();
        let mut applied = false;
        let step = InPlaceStep {
            target: SchemaClass::CurrentV19,
            version: 19,
            sql: "CREATE TABLE never(a);",
            requires: "needs exact v18",
            reached: "did not reach v19",
        };
        let refused = apply_in_place_with(&mut connection, &step, |_| {
            applied = true;
            Ok(())
        });
        assert!(
            matches!(refused, Err(AppError::InvalidRequest(message)) if message == "needs exact v18")
        );
        assert!(!applied);
        assert_eq!(
            SchemaClass::CurrentV19.predecessor(),
            Some(SchemaClass::CurrentV18)
        );
        assert_eq!(SchemaClass::CurrentV5.predecessor(), None);
        assert_eq!(SchemaClass::Fresh.predecessor(), None);
    }
}
