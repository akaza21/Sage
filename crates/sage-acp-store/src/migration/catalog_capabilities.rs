use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 35;
pub(super) const SQL: &str = include_str!("../../migrations/035_catalog_capabilities.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentCatalogCapabilities,
            version: VERSION,
            sql: SQL,
            requires: "catalog capabilities require the exact agent file writes schema",
            reached: "database did not reach the exact catalog capabilities schema",
        },
    )
}
