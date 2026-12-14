use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};

pub(super) const VERSION: u32 = 40;
pub(super) const SQL: &str = include_str!("../../migrations/040_chat_project_move_guard.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentChatProjectMoveGuard,
            version: VERSION,
            sql: SQL,
            requires: "chat project move guard requires the exact turn appClosed reason schema",
            reached: "database did not reach the exact chat project move guard schema",
        },
    )
}
