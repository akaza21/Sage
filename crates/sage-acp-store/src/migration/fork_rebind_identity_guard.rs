use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 41;
pub(super) const SQL: &str = include_str!("../../migrations/041_fork_rebind_identity_guard.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentForkRebindIdentityGuard,
            version: VERSION,
            sql: SQL,
            requires: "fork rebind identity guard requires the exact chat project move guard schema",
            reached: "database did not reach the exact fork rebind identity guard schema",
        },
    )
}
