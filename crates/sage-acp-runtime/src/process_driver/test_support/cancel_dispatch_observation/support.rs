use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
        EgressResolution, EgressToken, HarnessAdapter, ResourceMapper,
    },
    intent_validation::IntentSnapshot,
    process::TreeExit,
    transport::{Frame, FrameWriteOutcome, OutboundFrame},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SageTurnId,
    intent::{CapabilitySnapshotV1, SafeResourceRef, UnavailableResourceReason},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{project_seed, store::PrepareTurnCommand};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_process::error::LaunchError;

use super::super::super::{DriverClock, DriverMailbox, ProcessTreeControl, StdinTransport};
use crate::{BoundedThread, EgressTransport, JournalHandle, ProjectIntentAuthority};

pub(super) struct Authority(pub(super) IntentSnapshot);

impl ProjectIntentAuthority for Authority {
    fn current_snapshot(&self, _: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        Some(self.0.clone())
    }

    fn harness_turn_mode(&self, _: &RuntimeOwner) -> Option<&'static str> {
        Some("default")
    }

    fn harness_turn_access(&self, _: &RuntimeOwner) -> Option<SessionAccessMode> {
        Some(SessionAccessMode::ReadOnly)
    }
}

pub(super) struct Adapter {
    pub(super) cancel_count: Arc<AtomicUsize>,
}

impl HarnessAdapter for Adapter {
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        None
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        let token = match command {
            AdapterCommand::Cancel => {
                self.cancel_count.fetch_add(1, Ordering::SeqCst);
                EgressToken::cancel_request(1)
            }
            _ => EgressToken::request(1),
        };
        Ok(AdapterEgress::new(
            OutboundFrame::new(b"{}".to_vec()).unwrap(),
            token,
        ))
    }

    fn ingest(
        &mut self,
        _: &Frame,
        _: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![])
    }

    fn commit_mandatory_egress(&mut self, _: &EgressToken) -> Result<(), AdapterRuntimeError> {
        Ok(())
    }

    fn resolve_egress(
        &mut self,
        _: EgressToken,
        _: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        Ok(())
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        Ok(Vec::new())
    }

    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
}

pub(super) struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(&self, _: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Foreign)
    }
}

pub(super) struct CancelTransport {
    pub(super) writes: Arc<AtomicUsize>,
}

impl EgressTransport for CancelTransport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.writes.fetch_add(1, Ordering::SeqCst);
        FrameWriteOutcome::Complete
    }
}

impl StdinTransport for CancelTransport {
    fn close(&mut self) {}
}

pub(super) struct NoChildProcessControl {
    pub(super) zero_checks: Arc<AtomicUsize>,
}

impl ProcessTreeControl for NoChildProcessControl {
    type ZeroProof = ();

    fn request_termination(&self, _: TreeExit) -> Result<(), LaunchError> {
        Ok(())
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        Err(LaunchError::PlatformUnavailable)
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
        self.zero_checks.fetch_add(1, Ordering::SeqCst);
        Ok((TreeExit::Cancelled, ()))
    }

    fn stderr_watermark(&self) -> Option<u64> {
        Some(0)
    }
}

pub(super) struct TempRoot(pub(super) PathBuf);

impl TempRoot {
    pub(super) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("sage-cancel-obs-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) struct JournalCleanup {
    pub(super) journal: JournalHandle,
    pub(super) thread: Option<BoundedThread>,
}

impl JournalCleanup {
    pub(super) fn finish(mut self) {
        self.journal.close_when_drained();
        let wait_limit =
            Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.wal_convergence);
        if let Some(mut thread) = self.thread.take() {
            thread.wait(wait_limit).unwrap();
        }
    }
}

impl Drop for JournalCleanup {
    fn drop(&mut self) {
        self.journal.shutdown();
        if let Some(thread) = &mut self.thread {
            let _ = thread.wait(Duration::from_millis(
                sage_core::limits::LIMITS.deadlines_ms.tree_termination,
            ));
        }
    }
}

pub(super) struct ThreadCleanup {
    pub(super) thread: Option<BoundedThread>,
    pub(super) release: Option<mpsc::SyncSender<()>>,
    pub(super) mailbox: Arc<DriverMailbox>,
}

impl ThreadCleanup {
    pub(super) fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }

    pub(super) fn wait(&mut self) {
        self.release();
        let mut thread = self.thread.take().expect("test thread retained");
        thread
            .wait(Duration::from_millis(
                sage_core::limits::LIMITS.deadlines_ms.tree_termination,
            ))
            .unwrap();
    }
}

impl Drop for ThreadCleanup {
    fn drop(&mut self) {
        self.mailbox.close();
        self.release();
        if let Some(thread) = &mut self.thread {
            let _ = thread.wait(Duration::from_millis(
                sage_core::limits::LIMITS.deadlines_ms.tree_termination,
            ));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct CancelSnapshot {
    pub(super) state: String,
    pub(super) delivery_state: String,
    pub(super) turn_revision: i64,
    pub(super) session_projection_revision: i64,
    pub(super) chat_projection_revision: i64,
    pub(super) cancelling_facts: i64,
    pub(super) cancel_intent_facts: i64,
}

pub(super) fn cancel_snapshot(database: &Database, turn_id: &SageTurnId) -> CancelSnapshot {
    database
        .connection()
        .query_row(
            "SELECT t.state,t.delivery_state,t.revision,s.projection_revision,c.projection_revision,
                    (SELECT COUNT(*) FROM session_facts WHERE turn_id=t.id AND kind='turnCancelling'),
                    (SELECT COUNT(*) FROM session_facts WHERE turn_id=t.id AND kind='turnCancelIntent')
             FROM turns t
             JOIN agent_sessions s ON s.id=t.session_id
             JOIN chats c ON c.id=t.chat_id AND c.project_id=t.project_id
             WHERE t.id=?1",
            [turn_id.as_str()],
            |row| {
                Ok(CancelSnapshot {
                    state: row.get(0)?,
                    delivery_state: row.get(1)?,
                    turn_revision: row.get(2)?,
                    session_projection_revision: row.get(3)?,
                    chat_projection_revision: row.get(4)?,
                    cancelling_facts: row.get(5)?,
                    cancel_intent_facts: row.get(6)?,
                })
            },
        )
        .unwrap()
}

pub(super) fn wait_for_queued_control(mailbox: &DriverMailbox) {
    let deadline = Instant::now()
        + Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.cancel_dispatch);
    while mailbox.retained_usage().1.0 == 0 {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

pub(super) fn mailbox_deadline(clock: &dyn DriverClock, timeout_millis: u64) -> i64 {
    clock
        .now_millis()
        .saturating_add(i64::try_from(timeout_millis).unwrap_or(i64::MAX))
}

pub(super) fn seed_project(database: &Database, root: &Path) -> String {
    let root = sage_core::win32_path::simplified(&root.canonicalize().unwrap());
    let project_id = uuid::Uuid::new_v4().to_string();
    let root_id = uuid::Uuid::new_v4().to_string();
    let now = sage_core::time::now_millis();
    let mut connection = database.write_connection().unwrap();
    let transaction = connection.transaction().db().unwrap();
    project_seed::insert_project_row(&transaction, &project_id, "Project", now).unwrap();
    project_seed::insert_root(&transaction, &project_id, &root_id, &root, 0).unwrap();
    project_seed::seed_empty_project(&transaction, &project_id, Some(&root_id), now).unwrap();
    project_seed::seed_chat_in(&transaction, &project_id, None, now).unwrap();
    transaction.commit().db().unwrap();
    project_id
}
