use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const V21: &str = include_str!("../../migrations/021_acp_session_scope.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentV21,
            version: 21,
            sql: V21,
            requires: "session surfaces require exact schema v20",
            reached: "database did not reach exact schema v21",
        },
    )
}
