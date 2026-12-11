use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 24;
pub(super) const SQL: &str = include_str!("../../migrations/024_session_resume_link.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentResumeLink,
            version: VERSION,
            sql: SQL,
            requires: "session resume links require exact schema v23",
            reached: "database did not reach the exact session resume link schema",
        },
    )
}
