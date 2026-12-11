use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 36;
pub(super) const SQL: &str = include_str!("../../migrations/036_turn_usage_limit_reset.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentTurnUsageLimitReset,
            version: VERSION,
            sql: SQL,
            requires: "turn usage limit reset requires the exact catalog capabilities schema",
            reached: "database did not reach the exact turn usage limit reset schema",
        },
    )
}
