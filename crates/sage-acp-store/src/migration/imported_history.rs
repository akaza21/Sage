use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 29;
pub(super) const SQL: &str = include_str!("../../migrations/029_imported_session_history.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentImportedHistory,
            version: VERSION,
            sql: SQL,
            requires: "imported session histories require the exact undo intent index schema",
            reached: "database did not reach the exact imported history schema",
        },
    )
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    fn upgraded() -> Connection {
        let mut connection = Connection::open_in_memory().unwrap();
        schema_upgrade::build_fresh_v18(&mut connection).unwrap();
        workspace_changes::apply(&mut connection).unwrap();
        title_provenance::apply(&mut connection).unwrap();
        session_scope::apply(&mut connection).unwrap();
        notifications::apply(&mut connection).unwrap();
        config_choices::apply(&mut connection).unwrap();
        session_resume_link::apply(&mut connection).unwrap();
        title_source::apply(&mut connection).unwrap();
        session_facts_turn_index::apply(&mut connection).unwrap();
        operation_terminal_index::apply(&mut connection).unwrap();
        turn_undo_intent_indexes::apply(&mut connection).unwrap();
        connection
    }

    #[test]
    fn imported_history_upgrade_is_exact_idempotent_and_refuses_a_conflicting_table() {
        let mut connection = upgraded();
        apply(&mut connection).unwrap();
        apply(&mut connection).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&connection).unwrap(),
            SchemaClass::CurrentImportedHistory
        );
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            VERSION
        );

        let mut conflict = upgraded();
        conflict
            .execute_batch("CREATE TABLE acp_imported_histories(session_id TEXT);")
            .unwrap();
        assert!(apply(&mut conflict).is_err());
    }
}
