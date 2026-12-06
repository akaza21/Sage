use rusqlite::{Connection, TransactionBehavior};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::error::SqliteResultExt;

use super::super::{V15, V16, fingerprint::SchemaClass};
use super::{
    apply_through_v13, apply_v14, build_fresh_v14, verify_reached, verify_v8_foreign_keys,
};

pub(in crate::migration) fn apply_through_v14(connection: &mut Connection) -> AppResult<()> {
    apply_through_v13(connection)?;
    apply_v14(connection)
}

pub(in crate::migration) fn apply_through_v15(connection: &mut Connection) -> AppResult<()> {
    apply_through_v14(connection)?;
    apply_v15(connection)
}

pub(in crate::migration) fn apply_v15(connection: &mut Connection) -> AppResult<()> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    transaction.execute_batch(V15).db()?;
    #[cfg(any(test, feature = "test-support"))]
    super::super::test_failpoint::hit("v14-to-v15-after-schema")?;
    transaction
        .execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (15, ?1)",
            [now_millis()],
        )
        .db()?;
    transaction.pragma_update(None, "user_version", 15).db()?;
    verify_v8_foreign_keys(&transaction)?;
    transaction.commit().db()?;
    verify_reached(connection, SchemaClass::CurrentV15)
}

pub(in crate::migration) fn build_fresh_v15(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v14(connection)?;
    apply_v15(connection)
}

pub(in crate::migration) fn apply_through_v16(connection: &mut Connection) -> AppResult<()> {
    apply_through_v15(connection)?;
    apply_v16(connection)
}

pub(in crate::migration) fn apply_v16(connection: &mut Connection) -> AppResult<()> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    transaction.execute_batch(V16).db()?;
    transaction
        .execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (16, ?1)",
            [now_millis()],
        )
        .db()?;
    transaction.pragma_update(None, "user_version", 16).db()?;
    verify_v8_foreign_keys(&transaction)?;
    transaction.commit().db()?;
    verify_reached(connection, SchemaClass::CurrentV16)
}

pub(in crate::migration) fn build_fresh_v16(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v15(connection)?;
    apply_v16(connection)
}
