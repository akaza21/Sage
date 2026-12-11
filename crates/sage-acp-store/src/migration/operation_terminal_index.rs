use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 27;
pub(super) const SQL: &str =
    include_str!("../../migrations/027_browser_operation_terminal_index.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentOperationTerminalIndex,
            version: VERSION,
            sql: SQL,
            requires: "the browser operation terminal index requires the exact session facts Turn index schema",
            reached: "database did not reach the exact browser operation terminal index schema",
        },
    )
}
