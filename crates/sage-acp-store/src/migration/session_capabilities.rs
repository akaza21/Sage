use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 30;
pub(super) const SQL: &str = include_str!("../../migrations/030_session_capabilities.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentSessionCapabilities,
            version: VERSION,
            sql: SQL,
            requires: "session capabilities require the exact imported history schema",
            reached: "database did not reach the exact session capabilities schema",
        },
    )
}
