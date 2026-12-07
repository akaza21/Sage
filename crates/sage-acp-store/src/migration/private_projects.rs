use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 32;
pub(super) const SQL: &str = include_str!("../../migrations/032_private_chat_projects.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentPrivateProjects,
            version: VERSION,
            sql: SQL,
            requires: "private projects require the exact child thread states schema",
            reached: "database did not reach the exact private projects schema",
        },
    )
}
