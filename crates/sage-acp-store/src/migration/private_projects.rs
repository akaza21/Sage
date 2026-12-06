use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 32;
pub(super) const SQL: &str = include_str!("../../migrations/032_private_chat_projects.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentPrivateProjects) => {
            return Ok(());
        }
        SchemaClass::CurrentChildThreadStates => {}
        _ => return invalid("private projects require the exact child thread states schema"),
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentPrivateProjects {
        return invalid("database did not reach the exact private projects schema");
    }
    Ok(())
}
