use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 35;
pub(super) const SQL: &str = include_str!("../../migrations/035_catalog_capabilities.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentCatalogCapabilities) => {
            return Ok(());
        }
        SchemaClass::CurrentAgentFileWrites => {}
        _ => return invalid("catalog capabilities require the exact agent file writes schema"),
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentCatalogCapabilities {
        return invalid("database did not reach the exact catalog capabilities schema");
    }
    Ok(())
}
