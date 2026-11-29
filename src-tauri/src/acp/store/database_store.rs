use super::{
    AcpStore, StoreCommit, StoreError, StoreMutation, collect_provider_turn_spends, commit_batch,
};

pub(crate) struct DatabaseAcpStore {
    pub(super) database: sage_db::database::Database,
}

impl AcpStore for DatabaseAcpStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        let mut connection = self
            .database
            .write_connection()
            .map_err(|_| StoreError::Corrupt("storage recovery required"))?;
        let committed = commit_batch(&mut connection, batch)?;
        let spends = match batch {
            [StoreMutation::AdapterInboundBatch(command)] => {
                collect_provider_turn_spends(&connection, command)
            }
            _ => Vec::new(),
        };
        drop(connection);
        let usage = self.database.provider_usage();
        for spend in &spends {
            if let Err(error) = usage.record_turn_spend(spend) {
                tracing::warn!(%error, "failed to record provider turn spend");
            }
        }
        Ok(committed)
    }
}

impl super::DatabaseAcpStore {
    pub(crate) fn new(database: sage_db::database::Database) -> Self {
        Self { database }
    }
}
