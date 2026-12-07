use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 28;
pub(super) const SQL: &str = include_str!("../../migrations/028_turn_undo_intent_indexes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentTurnUndoIntentIndexes,
            version: VERSION,
            sql: SQL,
            requires: "undo intent indexes require the exact browser operation terminal index schema",
            reached: "database did not reach the exact undo intent index schema",
        },
    )
}
