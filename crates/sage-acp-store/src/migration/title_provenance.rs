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

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    #[test]
    fn upgrade_preserves_unknown_title_intent_and_is_exact_and_idempotent() {
        let mut connection = Connection::open_in_memory().unwrap();
        schema_upgrade::build_fresh_v18(&mut connection).unwrap();
        workspace_changes::apply(&mut connection).unwrap();
        connection.execute_batch("INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project','Project',1,1,1);
            INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at) VALUES('chat','project',0,'Chat: Chat',1,1);").unwrap();
        apply(&mut connection).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&connection).unwrap(),
            SchemaClass::CurrentV20
        );
        let row: (String, bool) = connection
            .query_row("SELECT title,title_is_default FROM chats", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(row, ("Chat: Chat".into(), false));
        let first = fingerprint::database_fingerprint(&connection).unwrap();
        apply(&mut connection).unwrap();
        assert_eq!(
            fingerprint::database_fingerprint(&connection).unwrap(),
            first
        );
        connection
            .execute("DELETE FROM schema_migrations WHERE version=20", [])
            .unwrap();
        connection.pragma_update(None, "user_version", 19).unwrap();
        assert!(apply(&mut connection).is_err());
    }
}
