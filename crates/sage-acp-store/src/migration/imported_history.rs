use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 29;
pub(super) const SQL: &str = include_str!("../../migrations/029_imported_session_history.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentImportedHistory,
            version: VERSION,
            sql: SQL,
            requires: "imported session histories require the exact undo intent index schema",
            reached: "database did not reach the exact imported history schema",
        },
    )
}
