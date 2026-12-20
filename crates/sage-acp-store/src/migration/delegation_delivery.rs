use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place_with, apply_step},
};

pub(super) const VERSION: u32 = 42;
pub(super) const SQL: &str = include_str!("../../migrations/042_delegation_delivery.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    let step = InPlaceStep {
        target: SchemaClass::CurrentDelegationDelivery,
        version: VERSION,
        sql: SQL,
        requires: "delegation delivery requires the exact fork rebind identity guard schema",
        reached: "database did not reach the exact delegation delivery schema",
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
