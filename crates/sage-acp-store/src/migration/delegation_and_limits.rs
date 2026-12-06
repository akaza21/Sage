use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::{
    fingerprint::{self, SchemaClass},
    invalid,
    step::apply_step,
};

pub(super) const VERSION: u32 = 37;
pub(super) const SQL: &str = include_str!("../../migrations/037_delegation_and_limits.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        schema if schema.has_reached(SchemaClass::CurrentDelegationAndLimits) => return Ok(()),
        SchemaClass::CurrentTurnUsageLimitReset => {}
        _ => {
            return invalid(
                "delegation and limits requires the exact turn usage limit reset schema",
            );
        }
    }
    connection
        .pragma_update(None, "legacy_alter_table", true)
        .db()?;
    let applied = apply_step(connection, VERSION, SQL);
    let _ = connection.pragma_update(None, "legacy_alter_table", false);
    applied?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentDelegationAndLimits {
        return invalid("database did not reach the exact delegation and limits schema");
    }
    Ok(())
}
