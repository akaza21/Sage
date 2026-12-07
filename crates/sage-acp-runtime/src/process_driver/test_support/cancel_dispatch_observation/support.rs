#[cfg(feature = "fixture")]
use std::sync::mpsc;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use sage_acp_core::transport::{FrameWriteOutcome, OutboundFrame};
#[cfg(feature = "fixture")]
use sage_acp_core::{
    adapter::{AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, EgressToken},
    intent_validation::IntentSnapshot,
    process::TreeExit,
};
#[cfg(feature = "fixture")]
use sage_acp_protocol::{access_mode::SessionAccessMode, contract::SageTurnId};
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectionRevision, RequiredText, RuntimeEpoch, SageChatId, SageProjectId,
    },
    intent::{CapabilitySnapshotV1, ExternalId},
    scheduler::{RuntimeOwner, Scheduler},
};
#[cfg(feature = "fixture")]
use sage_acp_store::store::PrepareTurnCommand;
use sage_acp_store::{
    project_seed,
    store::{
        AcpStore, ActivateSessionCommand, CompleteActivationCommand, SessionMutation,
        StartSessionCommand, load_chat_page,
    },
};
use sage_db::{database::Database, error::SqliteResultExt};
#[cfg(feature = "fixture")]
use sage_process::error::LaunchError;

use super::super::super::{DriverClock, StdinTransport};
#[cfg(feature = "fixture")]
use super::super::super::{DriverMailbox, ProcessTreeControl};
#[cfg(feature = "fixture")]
use crate::ProjectIntentAuthority;
use crate::{
    ActivationJournal, BoundedThread, CoordinatorActivationJournal, EgressTransport, JournalHandle,
    ProjectionMailbox, SessionCoordinator,
};

#[cfg(feature = "fixture")]
pub(super) struct Authority(pub(super) IntentSnapshot);

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
pub(super) fn cancel_adapter(
    cancel_count: Arc<AtomicUsize>,
) -> sage_acp_core::test_support::ScriptedAdapter {
    sage_acp_core::test_support::ScriptedAdapter::new()
        .on_command(move |_, command| {
            let token = match command {
                AdapterCommand::Cancel => {
                    cancel_count.fetch_add(1, Ordering::SeqCst);
                    EgressToken::cancel_request(1)
                }
                _ => EgressToken::request(1),
            };
            Ok(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                token,
            ))
        })
        .on_ingest(|_, _| AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![]))
}

#[cfg(feature = "fixture")]
pub(crate) use sage_acp_core::adapter::NoResources as Mapper;

pub(crate) struct CancelTransport {
    pub(crate) writes: Arc<AtomicUsize>,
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

#[cfg(feature = "fixture")]
pub(super) struct NoChildProcessControl {
    pub(super) zero_checks: Arc<AtomicUsize>,
}

#[cfg(feature = "fixture")]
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

pub(crate) struct JournalCleanup {
    pub(crate) journal: JournalHandle,
    pub(crate) thread: Option<BoundedThread>,
}

impl JournalCleanup {
    pub(crate) fn finish(mut self) {
        self.journal.close_when_drained();
        let wait_limit =
            Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.wal_convergence);
        if let Some(mut thread) = self.thread.take() {
            thread.wait(wait_limit).unwrap();
        }
    }

    #[cfg(test)]
    pub(crate) fn finish_before(mut self, deadline: Instant) {
        self.journal.close_when_drained();
        let wait_limit =
            Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.wal_convergence);
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("recovery test exceeded its whole-test deadline")
            .min(wait_limit);
        let result = self
            .thread
            .as_mut()
            .expect("journal thread retained")
            .wait_and_join(remaining);
        if result.is_ok() {
            self.thread.take();
        }
        result.unwrap();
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

#[cfg(feature = "fixture")]
pub(super) struct ThreadCleanup {
    pub(super) thread: Option<BoundedThread>,
    pub(super) release: Option<mpsc::SyncSender<()>>,
    pub(super) mailbox: Arc<DriverMailbox>,
}

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
pub(super) fn wait_for_queued_control(mailbox: &DriverMailbox) {
    let deadline = Instant::now()
        + Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.cancel_dispatch);
    while mailbox.retained_usage().1.0 == 0 {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

pub(crate) fn mailbox_deadline(clock: &dyn DriverClock, timeout_millis: u64) -> i64 {
    clock
        .now_millis()
        .saturating_add(i64::try_from(timeout_millis).unwrap_or(i64::MAX))
}

pub(crate) struct SeededActivatedSession {
    pub(crate) database: Database,
    pub(crate) project_id: SageProjectId,
    pub(crate) chat_id: SageChatId,
    pub(crate) now_millis: i64,
    pub(crate) publisher: Arc<ProjectionMailbox>,
    pub(crate) journal: JournalHandle,
    pub(crate) journal_task: JournalCleanup,
    pub(crate) scheduler: Scheduler,
    #[cfg(test)]
    pub(crate) sessions: SessionCoordinator,
    pub(crate) started: SessionMutation,
    pub(crate) epoch: RuntimeEpoch,
    pub(crate) activation_journal: CoordinatorActivationJournal,
    pub(crate) capabilities: CapabilitySnapshotV1,
    pub(crate) external_session: ExternalId,
    pub(crate) owner: RuntimeOwner,
    pub(crate) ready_projection_revision: ProjectionRevision,
}

#[expect(
    clippy::too_many_arguments,
    reason = "test fixture seeds full activated session record"
)]
pub(crate) async fn seed_activated_session<S: AcpStore + Send + 'static>(
    root: &Path,
    chat_id_str: &str,
    chat_title: &str,
    journal_name: &'static str,
    binding_name: &str,
    binding_byte: &str,
    artifact_byte: &str,
    start_intent: &str,
    activate_intent: &str,
    external_session_name: &str,
    make_store: impl FnOnce(&Database) -> S,
) -> SeededActivatedSession {
    let database = sage_acp_store::test_database::open_database(Path::new(":memory:")).unwrap();
    let project_id = SageProjectId::parse(seed_project(&database, root)).unwrap();
    let chat_id = SageChatId::parse(chat_id_str).unwrap();
    let now_millis = sage_core::time::now_millis();
    database
        .connection()
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at)
             VALUES (?1,?2,1,?3,0,?4,?4)",
            sage_db::rusqlite::params![chat_id.as_str(), project_id.as_str(), chat_title, now_millis],
        )
        .unwrap();
    let publisher = Arc::new(ProjectionMailbox::default());
    let (journal, runner) = JournalHandle::new(make_store(&database));
    let journal_thread = BoundedThread::spawn(journal_name, move || runner.run_blocking())
        .expect("spawn test journal");
    let journal_task = JournalCleanup {
        journal: journal.clone(),
        thread: Some(journal_thread),
    };
    let scheduler = Scheduler::new();
    let sessions = SessionCoordinator::new(journal.clone(), scheduler.clone(), publisher.clone());
    let initial = load_chat_page(
        &database.connection(),
        project_id.clone(),
        chat_id.clone(),
        None,
    )
    .unwrap();
    let binding_digest = binding_byte.repeat(32);
    let artifact_digest = artifact_byte.repeat(32);
    let started = sessions
        .start_session(StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: initial.projection_revision,
            client_intent_id: ClientIntentId::parse(start_intent).unwrap(),
            binding_id: RequiredText::new("binding", binding_name).unwrap(),
            binding_digest: binding_digest.clone(),
            harness_version: None,
            model_id: None,
            now_millis,
        })
        .await
        .unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let lease = sessions
        .activate_session(ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::parse(activate_intent).unwrap(),
            runtime_epoch: epoch,
            artifact_digest: artifact_digest.clone(),
            now_millis: now_millis + 1,
        })
        .await
        .unwrap();
    let capabilities = sage_acp_core::test_support::default_capabilities();
    let external_session = ExternalId::new("external", external_session_name).unwrap();
    let mut activation_journal = CoordinatorActivationJournal::new(lease);
    let ready_projection_revision = activation_journal
        .commit_ready(CompleteActivationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            runtime_epoch: epoch,
            binding_digest,
            artifact_digest,
            external_session_id: external_session.clone(),
            capabilities_json: serde_json::to_string(&capabilities).unwrap(),
            now_millis: now_millis + 2,
        })
        .await
        .unwrap()
        .projection_revision;
    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: epoch,
    };
    SeededActivatedSession {
        database,
        project_id,
        chat_id,
        now_millis,
        publisher,
        journal,
        journal_task,
        scheduler,
        #[cfg(test)]
        sessions,
        started,
        epoch,
        activation_journal,
        capabilities,
        external_session,
        owner,
        ready_projection_revision,
    }
}

pub(crate) fn seed_project(database: &Database, root: &Path) -> String {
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
