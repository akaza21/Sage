use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 34;
pub(super) const SQL: &str = include_str!("../../migrations/034_acp_agent_file_writes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentAgentFileWrites) => {
            return Ok(());
        }
        SchemaClass::CurrentSignInEvidenceIndexes => {}
        _ => return invalid("agent file writes require the exact sign-in evidence index schema"),
    }
    apply_step(connection, VERSION, SQL)?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentAgentFileWrites {
        return invalid("database did not reach the exact agent file writes schema");
    }
    Ok(())
}
