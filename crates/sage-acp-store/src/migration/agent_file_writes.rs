use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 34;
pub(super) const SQL: &str = include_str!("../../migrations/034_acp_agent_file_writes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentAgentFileWrites,
            version: VERSION,
            sql: SQL,
            requires: "agent file writes require the exact sign-in evidence index schema",
            reached: "database did not reach the exact agent file writes schema",
        },
    )
}
