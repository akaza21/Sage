use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 28;
pub(super) const SQL: &str = include_str!("../../migrations/028_turn_undo_intent_indexes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentTurnUndoIntentIndexes) => {
            return Ok(());
        }
        SchemaClass::CurrentOperationTerminalIndex => {}
        _ => {
            return invalid(
                "undo intent indexes require the exact browser operation terminal index schema",
            );
        }
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentTurnUndoIntentIndexes {
        return invalid("database did not reach the exact undo intent index schema");
    }
    Ok(())
}
