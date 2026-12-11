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
