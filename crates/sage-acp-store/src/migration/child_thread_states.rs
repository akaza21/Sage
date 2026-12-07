use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 31;
pub(super) const SQL: &str = include_str!("../../migrations/031_acp_child_thread_states.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentChildThreadStates,
            version: VERSION,
            sql: SQL,
            requires: "child thread states require the exact session capabilities schema",
            reached: "database did not reach the exact child thread states schema",
        },
    )
}
