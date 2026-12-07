use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    fingerprint::SchemaClass,
    step::{InPlaceStep, apply_in_place},
};
pub(super) const VERSION: u32 = 24;
pub(super) const SQL: &str = include_str!("../../migrations/024_session_resume_link.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    apply_in_place(
        connection,
        &InPlaceStep {
            target: SchemaClass::CurrentResumeLink,
            version: VERSION,
            sql: SQL,
            requires: "session resume links require exact schema v23",
            reached: "database did not reach the exact session resume link schema",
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
        connection
    }

    #[test]
    fn resume_link_upgrade_is_exact_idempotent_and_refuses_a_conflicting_column() {
        let mut connection = upgraded();
        apply(&mut connection).unwrap();
        apply(&mut connection).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&connection).unwrap(),
            SchemaClass::CurrentResumeLink
        );
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            VERSION
        );

        let mut conflict = upgraded();
        conflict
            .execute_batch("ALTER TABLE agent_sessions ADD COLUMN resumes_session_id TEXT;")
            .unwrap();
        assert!(apply(&mut conflict).is_err());
    }
}
