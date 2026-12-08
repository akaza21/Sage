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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use sage_acp_protocol::page_admission::PageReadAdmission;

    #[test]
    fn snapshot_database_work_does_not_run_on_the_async_executor_thread() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let admission = PageReadAdmission::default();
                let project = SageProjectId::parse("project").unwrap();
                let chat = SageChatId::parse("chat").unwrap();
                let lease = admission.try_acquire(&project, &chat).unwrap();
                let executor = std::thread::current().id();
                let result = read_off_thread(lease, move || {
                    assert_ne!(std::thread::current().id(), executor);
                    Err(SnapshotReadError::Unavailable)
                })
                .await;
                assert_eq!(result, Err(SnapshotReadError::Unavailable));
                assert!(admission.try_acquire(&project, &chat).is_ok());
            });
    }

    #[test]
    fn cancelled_caller_does_not_release_a_running_snapshot_read_slot() {
        struct ReleaseOnDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take() {
                    let _ = sender.send(());
                }
            }
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let admission = PageReadAdmission::default();
                let project = SageProjectId::parse("project").unwrap();
                let chat = SageChatId::parse("chat").unwrap();
                let _other_reads: Vec<_> = (0..3)
                    .map(|_| admission.try_acquire(&project, &chat).unwrap())
                    .collect();
                let lease = admission.try_acquire(&project, &chat).unwrap();
                let (started, ready) = tokio::sync::oneshot::channel();
                let (release, blocked) = tokio::sync::oneshot::channel();
                let release = ReleaseOnDrop(Some(release));
                let caller = tokio::spawn(read_off_thread(lease, move || {
                    started.send(()).unwrap();
                    blocked.blocking_recv().unwrap();
                    Err(SnapshotReadError::Unavailable)
                }));
                tokio::time::timeout(Duration::from_secs(2), ready)
                    .await
                    .unwrap()
                    .unwrap();
                caller.abort();
                assert!(caller.await.unwrap_err().is_cancelled());
                assert_eq!(
                    admission.try_acquire(&project, &chat).unwrap_err(),
                    sage_acp_protocol::page_admission::PageAdmissionError::Owner
                );
                drop(release);
                tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        if admission.try_acquire(&project, &chat).is_ok() {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            });
    }

    #[test]
    fn snapshot_owner_check_requires_current_head_and_exact_projection() {
        #[derive(Debug)]
        struct TestAnchor;
        impl sage_db::database::PathAnchor for TestAnchor {
            fn verify_path(&self, _: &std::path::Path) -> sage_core::error::AppResult<()> {
                Ok(())
            }
        }
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE chats(id TEXT,project_id TEXT,projection_revision INTEGER);
            CREATE TABLE chat_session_heads(project_id TEXT,chat_id TEXT,session_id TEXT);
            INSERT INTO chats VALUES('chat','project',7);
            INSERT INTO chat_session_heads VALUES('project','chat','session');",
            )
            .unwrap();
        let database = sage_db::database::Database::open(
            std::path::Path::new(":memory:"),
            connection,
            TestAnchor,
            sage_db::database::DatabaseOptions {
                reader_busy_timeout: Duration::from_millis(250),
                storage_limits: sage_db::physical_storage::StorageLimits::production(),
            },
        )
        .unwrap();
        let project = SageProjectId::parse("project").unwrap();
        let verify_current_owner = |revision: sage_acp_protocol::contract::ProjectionRevision,
                                    diff_ref: &DiffRef| {
            match sage_acp_store::read_file_snapshot(
                &database,
                &project,
                revision,
                diff_ref,
                Some(&[]),
            ) {
                Err(SnapshotReadError::Stale) => Err(SnapshotReadError::Stale),
                _ => Ok(()),
            }
        };
        let reference = DiffRef {
            project_id: "project".into(),
            chat_id: "chat".into(),
            session_id: "session".into(),
            runtime_epoch: 1,
            turn_id: "turn".into(),
            item_id: "item".into(),
            diff_ordinal: 0,
            snapshot_revision: 1,
            root_id: "root".into(),
            relative_path: "src/a.ts".into(),
            content_digest: "a".repeat(64),
        };
        let revision = sage_acp_protocol::contract::ProjectionRevision::new(7).unwrap();
        assert!(verify_current_owner(revision, &reference).is_ok());
        for field in ["project", "chat", "session"] {
            let mut forged = reference.clone();
            match field {
                "project" => forged.project_id = "foreign".into(),
                "chat" => forged.chat_id = "foreign".into(),
                _ => forged.session_id = "foreign".into(),
            }
            assert_eq!(
                verify_current_owner(revision, &forged),
                Err(SnapshotReadError::Stale)
            );
        }
        assert_eq!(
            verify_current_owner(
                sage_acp_protocol::contract::ProjectionRevision::new(6).unwrap(),
                &reference
            ),
            Err(SnapshotReadError::Stale)
        );
        database
            .connection()
            .execute("UPDATE chat_session_heads SET session_id='replacement'", [])
            .unwrap();
        assert_eq!(
            verify_current_owner(revision, &reference),
            Err(SnapshotReadError::Stale)
        );
    }
}
