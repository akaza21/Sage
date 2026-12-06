use rusqlite::Connection;
use sage_core::error::AppResult;

use super::super::{V15, V16, fingerprint::SchemaClass, step::apply_step_with};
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
    apply_step_with(connection, 15, V15, |transaction| {
        #[cfg(any(test, feature = "test-support"))]
        super::super::test_failpoint::hit("v14-to-v15-after-schema")?;
        verify_v8_foreign_keys(transaction)
    })?;
    verify_reached(connection, 15)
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
    apply_step_with(connection, 16, V16, verify_v8_foreign_keys)?;
    verify_reached(connection, 16)
}

pub(in crate::migration) fn build_fresh_v16(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v15(connection)?;
    apply_v16(connection)
}

pub(in crate::migration) fn upgrade_v14_through_v16(
    connection: &mut Connection,
    source_schema: SchemaClass,
) -> AppResult<()> {
    if !source_schema.has_reached(SchemaClass::CurrentV14) {
        apply_v14(connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV15) {
        apply_v15(connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV16) {
        apply_v16(connection)?;
    }
    Ok(())
}
