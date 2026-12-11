use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const V22: &str = include_str!("../../migrations/022_turn_notifications.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentV22,
            version: 22,
            sql: V22,
            requires: "turn notifications require exact schema v22",
            reached: "database did not reach exact schema v22",
        },
    )
}
