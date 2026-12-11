use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 25;
pub(super) const SQL: &str = include_str!("../../migrations/025_chat_title_source.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentTitleSource,
            version: VERSION,
            sql: SQL,
            requires: "chat title sources require the exact session resume link schema",
            reached: "database did not reach the exact chat title source schema",
        },
    )
}
