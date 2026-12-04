use super::*;

pub(super) const VERSION: u32 = 36;
pub(super) const SQL: &str = include_str!("../../../migrations/036_turn_usage_limit_reset.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        SchemaClass::CurrentTurnUsageLimitReset | SchemaClass::CurrentDelegationAndLimits => {
            return Ok(());
        }
        SchemaClass::CurrentCatalogCapabilities => {}
        _ => {
            return invalid(
                "turn usage limit reset requires the exact catalog capabilities schema",
            );
        }
    }
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    transaction.execute_batch(SQL).db()?;
    transaction
        .execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (?1,?2)",
            rusqlite::params![VERSION, now_millis()],
        )
        .db()?;
    transaction
        .pragma_update(None, "user_version", VERSION)
        .db()?;
    transaction.commit().db()?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentTurnUsageLimitReset {
        return invalid("database did not reach the exact turn usage limit reset schema");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::migration::test_schema::rollback_to_version;

    #[test]
    fn upgrades_populated_v35_preserving_rows_and_enforcing_usage_limit_constraints() {
        let mut connection = open_or_migrate(std::path::Path::new(":memory:")).unwrap();
        rollback_to_version(&connection, 35).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&connection).unwrap(),
            SchemaClass::CurrentCatalogCapabilities
        );

        let digest = "07".repeat(32);
        let artifact = "d".repeat(64);
        connection
            .execute_batch(&format!(
                "PRAGMA foreign_keys = ON;
                 INSERT INTO projects(id,name,created_at,updated_at,last_opened_at)
                   VALUES ('p1','Project',1,1,1);
                 INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at)
                   VALUES ('c1','p1',0,'Chat',0,1,1);
                 INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
                   VALUES ('s1','p1','c1',0,'antigravity-acp','{digest}','ext-s1','{{}}','active','hot',0,0,0,1,1);
                 INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
                   VALUES ('p1','c1','s1',1,'running','{artifact}',1);
                 INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                   VALUES ('t1','p1','c1','s1',1,0,'i1','failed','completeBytes',1,1,2,2),
                          ('t2','p1','c1','s1',1,1,'i2','failed','completeBytes',2,3,4,4);
                 INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,created_at)
                   VALUES ('p1','c1','s1','t1',1,'timeout','timed out',NULL,2);"
            ))
            .unwrap();

        // v35 rejects 'usageLimit' before migration 036 runs.
        assert!(
            connection
                .execute(
                    "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,created_at)
                     VALUES ('p1','c1','s1','t2',1,'usageLimit','429',NULL,4)",
                    [],
                )
                .is_err()
        );

        apply(&mut connection).unwrap();
        // Idempotent second call.
        apply(&mut connection).unwrap();

        let existing: (String, Option<String>, Option<i64>) = connection
            .query_row(
                "SELECT kind, message, resets_at_ms FROM acp_turn_terminal_reasons WHERE turn_id = 't1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(existing, ("timeout".into(), Some("timed out".into()), None));

        // v36 accepts 'usageLimit' with positive resets_at_ms.
        connection
            .execute(
                "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,resets_at_ms,created_at)
                 VALUES ('p1','c1','s1','t2',1,'usageLimit','Rate limited',NULL,1796292000000,4)",
                [],
            )
            .unwrap();
        let inserted: (String, Option<i64>) = connection
            .query_row(
                "SELECT kind, resets_at_ms FROM acp_turn_terminal_reasons WHERE turn_id = 't2'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(inserted, ("usageLimit".into(), Some(1_796_292_000_000)));

        // Non-positive resets_at_ms is rejected by CHECK constraint.
        assert!(
            connection
                .execute(
                    "UPDATE acp_turn_terminal_reasons SET resets_at_ms = 0 WHERE turn_id = 't2'",
                    [],
                )
                .is_err()
        );
    }
}
