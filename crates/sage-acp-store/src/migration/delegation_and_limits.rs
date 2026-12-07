use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place_with, apply_step},
};

pub(super) const VERSION: u32 = 37;
pub(super) const SQL: &str = include_str!("../../migrations/037_delegation_and_limits.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    let step = InPlaceStep {
        target: SchemaClass::CurrentDelegationAndLimits,
        version: VERSION,
        sql: SQL,
        requires: "delegation and limits requires the exact turn usage limit reset schema",
        reached: "database did not reach the exact delegation and limits schema",
    };
    apply_in_place_with(connection, &step, |connection| {
        connection
            .pragma_update(None, "legacy_alter_table", true)
            .db()?;
        let applied = apply_step(connection, VERSION, SQL);
        let _ = connection.pragma_update(None, "legacy_alter_table", false);
        applied
    })
}
