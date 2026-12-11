use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const V20: &str = include_str!("../../migrations/020_chat_title_provenance.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentV20,
            version: 20,
            sql: V20,
            requires: "Chat title provenance requires exact schema v19",
            reached: "database did not reach exact schema v20",
        },
    )
}
