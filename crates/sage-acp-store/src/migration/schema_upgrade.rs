use rusqlite::{Connection, OptionalExtension, Transaction};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::error::SqliteResultExt;

use crate::project_migration;

use super::{
    INITIAL, V2, V3, V6, V7, V8, V9, V10, V11, V12, V13, V14,
    fingerprint::{self, SchemaClass},
    invalid, legacy,
    step::{apply_step_with, immediate, record_version},
    tool_result_fold,
};

pub(crate) mod child_thread;
pub(crate) mod item_kind;
#[cfg(all(test, unix))]
pub(super) use child_thread::apply_through_v16;
#[cfg(test)]
pub(super) use child_thread::build_fresh_v16;
#[cfg(all(test, unix))]
pub(super) use item_kind::apply_through_v17;
pub(super) use item_kind::{
    apply_through_v18, apply_v17_steps, apply_v18_steps, build_fresh_v18,
    upgrade_current_through_v9,
};

pub(super) fn apply_through_v11(connection: &mut Connection) -> AppResult<()> {
    let versions = connection
        .prepare("SELECT version FROM schema_migrations ORDER BY version LIMIT 11")
        .db()?
        .query_map([], |row| row.get::<_, i64>(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if versions.is_empty()
        || versions.len() > 11
        || versions
            .iter()
            .enumerate()
            .any(|(index, version)| *version != index as i64 + 1)
    {
        return invalid("replacement source has unsupported migration history");
    }
    let last = versions.last().copied().unwrap_or(0);
    if last == 11 {
        return Ok(());
    }
    if last < 2 {
        connection.execute_batch(V2).db()?;
    }
    if last < 3 {
        connection.execute_batch(V3).db()?;
    }
    if last < 4 {
        project_migration::migrate(connection)?;
    }
    if last < 5 {
        apply_v5(connection)?;
    }
    if last < 6 {
        apply_v6_and_v7_atomically(connection)?;
        apply_v8(connection)?;
        apply_v9(connection)?;
        apply_v10(connection)?;
        return apply_v11(connection);
    }
    if last < 7 {
        apply_v7(connection)?;
        apply_v8(connection)?;
        apply_v9(connection)?;
        apply_v10(connection)?;
        return apply_v11(connection);
    }
    if last < 8 {
        apply_v8(connection)?;
    }
    if last < 9 {
        apply_v9(connection)?;
    }
    if last < 10 {
        apply_v10(connection)?;
    }
    apply_v11(connection)
}

pub(super) fn apply_through_v12(connection: &mut Connection) -> AppResult<()> {
    apply_through_v11(connection)?;
    apply_v12(connection)
}

pub(super) fn apply_through_v13(connection: &mut Connection) -> AppResult<()> {
    apply_through_v12(connection)?;
    apply_v13(connection)
}

pub(super) fn apply_v5(connection: &mut Connection) -> AppResult<()> {
    immediate(connection, |transaction| {
        legacy::convert(transaction, now_millis())?;
        verify_foreign_keys(transaction, "ACP migration failed its foreign-key check")
    })?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentV5 {
        return invalid("database did not reach exact schema v5");
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn apply_v6(connection: &mut Connection) -> AppResult<()> {
    immediate(connection, apply_v6_steps)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentV6 {
        return invalid("database did not reach exact schema v6");
    }
    Ok(())
}

pub(super) fn apply_v7(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        immediate(connection, |transaction| {
            apply_v7_steps(transaction)?;
            verify_v7_foreign_keys(transaction)
        })
    })?;
    verify_reached(connection, 7)
}

pub(super) fn apply_v6_and_v7_atomically(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        immediate(connection, |transaction| {
            apply_v6_steps(transaction)?;
            #[cfg(any(test, feature = "test-support"))]
            super::test_failpoint::hit("v5-to-v7-after-v6")?;
            apply_v7_steps(transaction)?;
            verify_v7_foreign_keys(transaction)
        })
    })?;
    verify_reached(connection, 7)
}

pub(super) fn apply_v8(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        apply_step_with(connection, 8, V8, verify_v8_foreign_keys)
    })?;
    verify_reached(connection, 8)
}

pub(super) fn apply_v9(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        apply_step_with(connection, 9, V9, |transaction| {
            #[cfg(any(test, feature = "test-support"))]
            super::test_failpoint::hit("v8-to-v9-after-schema")?;
            verify_v8_foreign_keys(transaction)
        })
    })?;
    verify_reached(connection, 9)
}

pub(super) fn apply_v10(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        apply_step_with(connection, 10, V10, verify_v8_foreign_keys)
    })?;
    verify_reached(connection, 10)
}

pub(super) fn apply_v11(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        apply_step_with(connection, 11, V11, |transaction| {
            tool_result_fold::apply(transaction)?;
            verify_v8_foreign_keys(transaction)
        })
    })?;
    verify_reached(connection, 11)
}

pub(super) fn apply_v12(connection: &mut Connection) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        apply_step_with(connection, 12, V12, verify_v8_foreign_keys)
    })?;
    verify_reached(connection, 12)
}

pub(super) fn apply_v13(connection: &mut Connection) -> AppResult<()> {
    apply_step_with(connection, 13, V13, verify_v8_foreign_keys)?;
    verify_reached(connection, 13)
}

pub(super) fn apply_v14(connection: &mut Connection) -> AppResult<()> {
    apply_step_with(connection, 14, V14, |transaction| {
        #[cfg(any(test, feature = "test-support"))]
        super::test_failpoint::hit("v13-to-v14-after-schema")?;
        verify_v8_foreign_keys(transaction)
    })?;
    verify_reached(connection, 14)
}

fn with_foreign_keys_disabled(
    connection: &mut Connection,
    migration: impl FnOnce(&mut Connection) -> AppResult<()>,
) -> AppResult<()> {
    let foreign_keys: bool = connection
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .db()?;
    if foreign_keys {
        connection.pragma_update(None, "foreign_keys", "OFF").db()?;
    }
    let result = migration(connection);
    if foreign_keys {
        connection.pragma_update(None, "foreign_keys", "ON").db()?;
    }
    result
}

fn apply_v6_steps(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(V6).db()?;
    record_version(transaction, 6)
}

fn apply_v7_steps(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch(V7).db()?;
    record_version(transaction, 7)
}

fn verify_reached(connection: &Connection, version: u32) -> AppResult<()> {
    if Some(fingerprint::classify_connection(connection)?) != SchemaClass::at_version(version) {
        return invalid("database did not reach the expected schema version");
    }
    Ok(())
}

fn verify_v8_foreign_keys(transaction: &Transaction<'_>) -> AppResult<()> {
    verify_foreign_keys(
        transaction,
        "ACP permission-decision migration failed its foreign-key check",
    )
}

fn verify_v7_foreign_keys(transaction: &Transaction<'_>) -> AppResult<()> {
    verify_foreign_keys(
        transaction,
        "ACP activation-abort migration failed its foreign-key check",
    )
}

fn verify_foreign_keys(connection: &Connection, failure: &str) -> AppResult<()> {
    let foreign_key_error = connection
        .query_row("PRAGMA foreign_key_check", [], |_| Ok(true))
        .optional()
        .db()?
        .unwrap_or(false);
    if foreign_key_error {
        return invalid(failure);
    }
    Ok(())
}

pub(super) fn build_fresh_v11(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v10(connection)?;
    apply_v11(connection)
}

pub(super) fn build_fresh_v12(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v11(connection)?;
    apply_v12(connection)
}

pub(super) fn build_fresh_v13(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v12(connection)?;
    apply_v13(connection)
}

pub(super) fn build_fresh_v14(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v13(connection)?;
    apply_v14(connection)
}

#[cfg(test)]
pub(super) fn build_fresh_v9(connection: &mut Connection) -> AppResult<()> {
    connection.execute_batch(INITIAL).db()?;
    connection.execute_batch(V2).db()?;
    connection.execute_batch(V3).db()?;
    project_migration::migrate(connection)?;
    apply_v5(connection)?;
    apply_v6_and_v7_atomically(connection)?;
    apply_v8(connection)?;
    apply_v9(connection)
}

pub(super) fn build_fresh_v10(connection: &mut Connection) -> AppResult<()> {
    connection.execute_batch(INITIAL).db()?;
    connection.execute_batch(V2).db()?;
    connection.execute_batch(V3).db()?;
    project_migration::migrate(connection)?;
    apply_v5(connection)?;
    apply_v6_and_v7_atomically(connection)?;
    apply_v8(connection)?;
    apply_v9(connection)?;
    apply_v10(connection)
}
