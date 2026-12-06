use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 30;
pub(super) const SQL: &str = include_str!("../../migrations/030_session_capabilities.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentSessionCapabilities) => {
            return Ok(());
        }
        SchemaClass::CurrentImportedHistory => {}
        _ => return invalid("session capabilities require the exact imported history schema"),
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentSessionCapabilities {
        return invalid("database did not reach the exact session capabilities schema");
    }
    Ok(())
}
