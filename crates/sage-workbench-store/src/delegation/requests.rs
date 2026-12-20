use rusqlite::{OptionalExtension, params};
use sage_core::time::now_millis;
use sage_db::{database::Database, error::SqliteResultExt};

use super::{
    DelegationStoreError, DelegationToolKind, MAX_REQUESTS_PER_PARENT, REQUEST_RETENTION_MS,
};

pub fn lookup_delegation_request(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    tool: DelegationToolKind,
    client_request_id: &str,
    args_sha256: [u8; 32],
) -> Result<Option<String>, DelegationStoreError> {
    let existing: Option<(Vec<u8>, String)> = database
        .connection()
        .query_row(
            "SELECT args_sha256, result_json FROM delegation_requests
             WHERE project_id=?1 AND parent_chat_id=?2 AND tool=?3 AND client_request_id=?4",
            params![project_id, parent_chat_id, tool.as_str(), client_request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?;
    match existing {
        Some((stored_digest, stored_json))
            if stored_digest.as_slice() == args_sha256.as_slice() =>
        {
            Ok(Some(stored_json))
        }
        Some(_) => Err(DelegationStoreError::RequestIdConflict),
        None => Ok(None),
    }
}

pub fn record_delegation_request(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    tool: DelegationToolKind,
    client_request_id: &str,
    args_sha256: [u8; 32],
    result_json: &str,
) -> Result<(), DelegationStoreError> {
    if result_json.len() > 16_384 {
        return Err(DelegationStoreError::InvalidInput(
            "Delegation request result exceeds 16 KiB".into(),
        ));
    }
    let now = now_millis();
    let cutoff = now.saturating_sub(REQUEST_RETENTION_MS);
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    tx.execute(
        "DELETE FROM delegation_requests
         WHERE project_id=?1 AND parent_chat_id=?2 AND created_at < ?3",
        params![project_id, parent_chat_id, cutoff],
    )
    .db()?;
    tx.execute(
        "INSERT OR REPLACE INTO delegation_requests(
           project_id,parent_chat_id,tool,client_request_id,args_sha256,result_json,created_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            project_id,
            parent_chat_id,
            tool.as_str(),
            client_request_id,
            args_sha256.as_slice(),
            result_json,
            now,
        ],
    )
    .db()?;
    tx.execute(
        "DELETE FROM delegation_requests
         WHERE project_id=?1 AND parent_chat_id=?2
           AND rowid NOT IN (
             SELECT rowid FROM delegation_requests
             WHERE project_id=?1 AND parent_chat_id=?2
             ORDER BY created_at DESC, rowid DESC LIMIT ?3
           )",
        params![project_id, parent_chat_id, MAX_REQUESTS_PER_PARENT],
    )
    .db()?;
    tx.commit().db()?;
    Ok(())
}
