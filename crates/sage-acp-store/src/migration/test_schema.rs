//! Roll current, populated fixtures back with their exact historical schema.
use super::*;

pub fn rollback_to_version(connection: &Connection, version: u32) -> AppResult<()> {
    if !(26..CURRENT_SCHEMA_VERSION).contains(&version) {
        return invalid("fixture rollback supports schemas 26 through the previous version");
    }
    if fingerprint::classify_connection(connection)? != fingerprint::CURRENT_SCHEMA {
        return invalid("fixture rollback requires the exact current schema");
    }
    let transaction = connection.unchecked_transaction().db()?;
    if version < 38 {
        transaction
            .execute_batch("DROP INDEX idx_items_project_updated;")
            .db()?;
    }
    if version < 37 {
        transaction
            .execute_batch("DROP TABLE delegated_subthreads;")
            .db()?;
        for (table, cols) in [
            (
                "acp_project_usage",
                "project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision",
            ),
            (
                "acp_session_usage",
                "project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision",
            ),
            (
                "acp_store_usage",
                "singleton,chat_count,session_count,turn_count,item_count,item_bytes,fact_count,fact_bytes,shared_payload_bytes,revision",
            ),
        ] {
            let table_sql = historical_object_sql(36, "table", table)?;
            transaction
                .execute_batch(&format!(
                    "CREATE TEMP TABLE _rollback_{table} AS SELECT {cols} FROM {table};
                     DROP TABLE {table};
                     {table_sql};
                     INSERT INTO {table} ({cols}) SELECT {cols} FROM _rollback_{table};
                     DROP TABLE _rollback_{table};"
                ))
                .db()?;
        }
    }
    if version < 36 {
        let table_sql = historical_object_sql(35, "table", "acp_turn_terminal_reasons")?;
        transaction
            .execute_batch(&format!(
                "CREATE TEMP TABLE _rollback_terminal_reasons AS
                  SELECT project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,created_at
                  FROM acp_turn_terminal_reasons;
                 DROP TABLE acp_turn_terminal_reasons;
                 {table_sql};
                 INSERT INTO acp_turn_terminal_reasons
                  (project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,created_at)
                 SELECT project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,created_at
                 FROM _rollback_terminal_reasons;
                 DROP TABLE _rollback_terminal_reasons;"
            ))
            .db()?;
    }
    for (introduced, sql) in [
        (35, super::session_capabilities::SQL),
        (34, "DROP TABLE acp_agent_file_writes;"),
        (
            33,
            "DROP INDEX idx_session_facts_sign_in_refusal;
              DROP INDEX idx_session_facts_session_intent;",
        ),
        (
            32,
            "DROP INDEX idx_projects_kind_created;
              ALTER TABLE projects DROP COLUMN kind;",
        ),
        (31, "DROP TABLE acp_child_thread_states;"),
        (
            29,
            "DROP TABLE acp_imported_histories;
              DROP INDEX idx_agent_sessions_external_session;",
        ),
        (
            28,
            "DROP INDEX idx_session_facts_undo_start;
              DROP INDEX idx_session_facts_undo_recovery;
              DROP INDEX idx_session_facts_undo_settled;",
        ),
        (
            27,
            "DROP INDEX idx_session_facts_operation_start;
              DROP INDEX idx_session_facts_operation_terminal;",
        ),
    ] {
        if version < introduced {
            transaction.execute_batch(sql).db()?;
        }
    }
    if version < 30 {
        let trigger =
            historical_object_sql(version, "trigger", "deny_agent_session_identity_mutation")?;
        transaction
            .execute_batch(&format!(
                "DROP TRIGGER deny_agent_session_identity_mutation; {trigger};"
            ))
            .db()?;
    }
    transaction
        .execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [version],
        )
        .db()?;
    transaction
        .pragma_update(None, "user_version", version)
        .db()?;
    // Validate before committing so omitted rollback steps fail at the fixture.
    fingerprint::classify_connection(&transaction)?;
    transaction.commit().db()
}

pub fn create_v4(path: &std::path::Path, event: bool) {
    let mut connection = Connection::open(path).unwrap();
    connection.execute_batch(super::INITIAL).unwrap();
    connection.execute_batch(super::V2).unwrap();
    connection.execute_batch(super::V3).unwrap();
    crate::project_migration::migrate(&mut connection).unwrap();
    connection.execute("INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES ('project-a','Project',1,1,1)", []).unwrap();
    let root = path.parent().unwrap().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let canonical = root.canonicalize().unwrap();
    connection.execute("INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal) VALUES ('root-a','project-a',?1,?2,0)", rusqlite::params![canonical.to_string_lossy().into_owned(), sage_project::conservative_overlap_key(&canonical)]).unwrap();
    connection.execute("INSERT INTO workbench_tabs(id,project_id,kind,title,position,pinned,dirty,status,metadata_json,created_at,updated_at) VALUES ('chat-a','project-a','chat','Chat',0,0,0,NULL,'{}',1,1)", []).unwrap();
    if event {
        connection.execute("INSERT INTO agent_sessions(id,project_id,chat_tab_id,harness_id,status,last_committed_sequence,created_at,updated_at) VALUES ('session-a','project-a','chat-a','simulator','complete',1,1,2)", []).unwrap();
        connection.execute("INSERT INTO session_events(id,session_id,sequence,kind,payload_json,created_at) VALUES ('event-1','session-a',1,'message','{\"role\":\"assistant\",\"text\":\"hello\"}',2)", []).unwrap();
    }
    connection.close().unwrap();
}
