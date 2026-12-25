use rusqlite::{Connection, params};
use sage_core::time::now_millis;
use sage_db::{database::Database, error::SqliteResultExt, query::Query};

use super::{
    DelegationStoreError, DelegationToolKind, MAX_REQUESTS_PER_PARENT, REQUEST_RETENTION_MS,
};

#[derive(Clone, Copy)]
pub struct DelegationRequest<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub tool: DelegationToolKind,
    pub client_request_id: &'a str,
    pub args_sha256: [u8; 32],
}

impl DelegationRequest<'_> {
    pub fn recorded_result(
        &self,
        database: &Database,
    ) -> Result<Option<String>, DelegationStoreError> {
        self.recorded_result_in(&database.connection())
    }

    pub(super) fn recorded_result_in(
        &self,
        connection: &Connection,
    ) -> Result<Option<String>, DelegationStoreError> {
        let recorded: Option<([u8; 32], String)> = connection.maybe(
            "SELECT args_sha256, result_json FROM delegation_requests
             WHERE project_id=?1 AND parent_chat_id=?2 AND tool=?3 AND client_request_id=?4",
            params![
                self.project_id,
                self.parent_chat_id,
                self.tool.as_str(),
                self.client_request_id
            ],
            |row| row.try_into(),
        )?;
        match recorded {
            Some((digest, _)) if digest != self.args_sha256 => {
                Err(DelegationStoreError::RequestIdConflict)
            }
            recorded => Ok(recorded.map(|(_, result)| result)),
        }
    }

    pub fn record(
        &self,
        database: &Database,
        result_json: &str,
    ) -> Result<(), DelegationStoreError> {
        let mut connection = database.write_connection()?;
        let tx = connection.transaction().db()?;
        self.record_in(&tx, result_json)?;
        tx.commit().db()?;
        Ok(())
    }

    pub(super) fn record_in(
        &self,
        connection: &Connection,
        result_json: &str,
    ) -> Result<(), DelegationStoreError> {
        if result_json.len() > 16_384 {
            return Err(DelegationStoreError::InvalidInput(
                "Delegation request result exceeds 16 KiB".into(),
            ));
        }
        let now = now_millis();
        connection.run(
            "DELETE FROM delegation_requests
             WHERE project_id=?1 AND parent_chat_id=?2 AND created_at < ?3",
            params![
                self.project_id,
                self.parent_chat_id,
                now.saturating_sub(REQUEST_RETENTION_MS)
            ],
        )?;
        connection.run(
            "INSERT OR REPLACE INTO delegation_requests(
               project_id,parent_chat_id,tool,client_request_id,args_sha256,result_json,created_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                self.project_id,
                self.parent_chat_id,
                self.tool.as_str(),
                self.client_request_id,
                self.args_sha256,
                result_json,
                now,
            ],
        )?;
        connection.run(
            "DELETE FROM delegation_requests
             WHERE project_id=?1 AND parent_chat_id=?2 AND rowid NOT IN (
               SELECT rowid FROM delegation_requests
               WHERE project_id=?1 AND parent_chat_id=?2
               ORDER BY created_at DESC, rowid DESC LIMIT ?3)",
            params![
                self.project_id,
                self.parent_chat_id,
                MAX_REQUESTS_PER_PARENT
            ],
        )?;
        Ok(())
    }
}
