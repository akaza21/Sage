use super::*;

pub(super) const VERSION: u32 = 37;
pub(super) const SQL: &str = include_str!("../../../migrations/037_delegation_and_limits.sql");

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    match fingerprint::classify_connection(connection)? {
        SchemaClass::CurrentDelegationAndLimits => return Ok(()),
        SchemaClass::CurrentTurnUsageLimitReset => {}
        _ => {
            return invalid(
                "delegation and limits requires the exact turn usage limit reset schema",
            );
        }
    }
    connection
        .pragma_update(None, "legacy_alter_table", true)
        .db()?;
    let applied = (|| -> AppResult<()> {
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
        Ok(())
    })();
    let _ = connection.pragma_update(None, "legacy_alter_table", false);
    applied?;
    if fingerprint::classify_connection(connection)? != SchemaClass::CurrentDelegationAndLimits {
        return invalid("database did not reach the exact delegation and limits schema");
    }
    Ok(())
}
