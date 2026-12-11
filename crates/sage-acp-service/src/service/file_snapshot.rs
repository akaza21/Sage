use super::*;
use sage_acp_protocol::{
    file_diff::{DiffRef, SnapshotData, SnapshotReadError},
    page_admission::PageReadLease,
};

impl AcpService {
    pub async fn read_file_snapshot(
        &self,
        project_id: &SageProjectId,
        expected_revision: sage_acp_protocol::contract::ProjectionRevision,
        diff_ref: DiffRef,
        lease: PageReadLease,
    ) -> Result<SnapshotData, SnapshotReadError> {
        if diff_ref.project_id != project_id.as_str() {
            return Err(SnapshotReadError::Forbidden);
        }
        diff_ref.validate()?;
        let database = self.database.clone();
        let project_id = project_id.clone();
        read_off_thread(lease, move || {
            read_snapshot(&database, &project_id, expected_revision, &diff_ref)
        })
        .await
    }
}

async fn read_off_thread(
    lease: PageReadLease,
    read: impl FnOnce() -> Result<SnapshotData, SnapshotReadError> + Send + 'static,
) -> Result<SnapshotData, SnapshotReadError> {
    sage_core::rt::spawn_blocking(move || {
        let _lease = lease;
        read()
    })
    .await
    .map_err(|_| SnapshotReadError::Corrupt)?
}

fn read_snapshot(
    database: &Database,
    project_id: &SageProjectId,
    expected_revision: sage_acp_protocol::contract::ProjectionRevision,
    diff_ref: &DiffRef,
) -> Result<SnapshotData, SnapshotReadError> {
    sage_acp_store::read_file_snapshot(database, project_id, expected_revision, diff_ref, None)
}
