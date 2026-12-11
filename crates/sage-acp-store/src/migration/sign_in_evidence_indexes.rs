use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 33;
pub(super) const SQL: &str = include_str!("../../migrations/033_sign_in_evidence_indexes.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentSignInEvidenceIndexes,
            version: VERSION,
            sql: SQL,
            requires: "sign-in evidence indexes require the exact private projects schema",
            reached: "database did not reach the exact sign-in evidence index schema",
        },
    )
}
