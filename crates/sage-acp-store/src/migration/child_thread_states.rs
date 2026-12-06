use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 31;
pub(super) const SQL: &str = include_str!("../../migrations/031_acp_child_thread_states.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentChildThreadStates) => {
            return Ok(());
        }
        SchemaClass::CurrentSessionCapabilities => {}
        _ => return invalid("child thread states require the exact session capabilities schema"),
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentChildThreadStates {
        return invalid("database did not reach the exact child thread states schema");
    }
    Ok(())
}
