use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 26;
pub(super) const SQL: &str = include_str!("../../migrations/026_session_facts_turn_index.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentSessionFactsTurnIndex,
            version: VERSION,
            sql: SQL,
            requires: "the session facts Turn index requires the exact title source schema",
            reached: "database did not reach the exact session facts Turn index schema",
        },
    )
}
