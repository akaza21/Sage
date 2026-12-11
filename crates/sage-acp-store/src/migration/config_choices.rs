use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const V23: &str = include_str!("../../migrations/023_session_config_choices.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentV23,
            version: 23,
            sql: V23,
            requires: "session config choices require exact schema v22",
            reached: "database did not reach exact schema v23",
        },
    )
}
