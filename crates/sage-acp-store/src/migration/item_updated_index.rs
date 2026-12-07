use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 38;
pub(super) const SQL: &str = include_str!("../../migrations/038_item_updated_index.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentItemUpdatedIndex,
            version: VERSION,
            sql: SQL,
            requires: "the item updated index requires the exact delegation and limits schema",
            reached: "database did not reach the exact item updated index schema",
        },
    )
}
