use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const V19: &str = include_str!("../../migrations/019_turn_workspace_changes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentV19,
            version: 19,
            sql: V19,
            requires: "workspace summaries require exact schema v18",
            reached: "database did not reach exact schema v19",
        },
    )
}
