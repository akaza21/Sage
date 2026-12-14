use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 39;
pub(super) const SQL: &str = include_str!("../../migrations/039_turn_app_closed_reason.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentTurnAppClosedReason,
            version: VERSION,
            sql: SQL,
            requires: "turn appClosed reason requires the exact item updated index schema",
            reached: "database did not reach the exact turn appClosed reason schema",
        },
    )
}
