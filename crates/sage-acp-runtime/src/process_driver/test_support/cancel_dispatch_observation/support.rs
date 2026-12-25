use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use sage_acp_core::{
    EgressTransport, FrameWriteOutcome, IntentSnapshot, OutboundFrame, Prompt, TreeExit,
    test_support::idle_intent_snapshot,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageChatId,
        SageProjectId,
    },
    intent::{CapabilitySnapshotV1, ExternalId},
    scheduler::{RuntimeOwner, Scheduler},
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, DatabaseAcpStore, PrepareTurnCommand,
    StartSessionCommand, load_chat_page,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_process::error::LaunchError;

use super::super::super::{ProcessTreeControl, StdinTransport};
use crate::{
    ActivatedSession, ActivationJournal, BoundedThread, CoordinatorActivationJournal, DriverClock,
    DriverMailbox, FirstTurnWorkerContext, HostPromptIntent, JournalHandle, ProjectIntentAuthority,
    ProjectionMailbox, SendCoordinator, SessionCoordinator,
};

pub(crate) struct Authority(pub(crate) IntentSnapshot);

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

#[derive(Clone)]
pub(crate) struct NoChildProcessControl;

impl ProcessTreeControl for NoChildProcessControl {
    type ZeroProof = ();

    fn request_termination(&self, _: TreeExit) -> Result<(), LaunchError> {
        Ok(())
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        Err(LaunchError::PlatformUnavailable)
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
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

pub(crate) struct SeededActivatedSession {
    pub(crate) database: Database,
    pub(crate) now_millis: i64,
    pub(crate) publisher: Arc<ProjectionMailbox>,
    pub(crate) journal: JournalHandle,
    pub(crate) journal_task: JournalCleanup,
    pub(crate) scheduler: Scheduler,
    pub(crate) sessions: SessionCoordinator,
    pub(crate) activation_journal: CoordinatorActivationJournal,
    pub(crate) capabilities: CapabilitySnapshotV1,
    pub(crate) external_session: ExternalId,
    pub(crate) owner: RuntimeOwner,
    pub(crate) ready_projection_revision: ProjectionRevision,
}

impl SeededActivatedSession {
    pub(crate) fn activated(&self) -> ActivatedSession {
        ActivatedSession::for_test(
            self.owner.clone(),
            [0x11; 32],
            self.external_session.clone(),
            self.capabilities.clone(),
        )
    }

    pub(crate) fn worker_context(
        &self,
        clock: Arc<dyn DriverClock>,
        mailbox: Arc<DriverMailbox>,
        session_recovery: Option<SessionCoordinator>,
    ) -> FirstTurnWorkerContext<Authority> {
        let snapshot = idle_intent_snapshot(&self.owner, self.ready_projection_revision);
        FirstTurnWorkerContext {
            owner: self.owner.clone(),
            coordinator: SendCoordinator::new(
                Arc::new(Authority(snapshot)),
                self.journal.clone(),
                self.publisher.clone(),
            ),
            journal: self.journal.clone(),
            publisher: self.publisher.clone(),
            clock,
            mailbox,
            session_recovery,
            zero_sequence: AtomicU64::new(0),
        }
    }

    pub(crate) fn first_prompt(&self) -> HostPromptIntent {
        let owner = &self.owner;
        HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: owner.project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                expected_projection_revision: self.ready_projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt: Prompt::new("prompt", "first message").unwrap(),
                now_millis: self.now_millis + 3,
            },
            access_mode: SessionAccessMode::ReadOnly,
        }
    }
}

pub(crate) async fn seed_activated_session(root: &Path) -> SeededActivatedSession {
    let database = sage_acp_store::test_database::open_database(Path::new(":memory:")).unwrap();
    let project_id = SageProjectId::parse(seed_project(&database, root)).unwrap();
    let chat_id = SageChatId::parse("chat-live").unwrap();
    let now_millis = sage_core::time::now_millis();
    database
        .connection()
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at)
             VALUES (?1,?2,1,'Live',0,?3,?3)",
            sage_db::rusqlite::params![chat_id.as_str(), project_id.as_str(), now_millis],
        )
        .unwrap();
    let publisher = Arc::new(ProjectionMailbox::default());
    let (journal, runner) = JournalHandle::new(DatabaseAcpStore::new(database.clone()));
    let journal_thread = BoundedThread::spawn("live-journal", move || runner.run_blocking())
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
    let binding_digest = "11".repeat(32);
    let artifact_digest = "22".repeat(32);
    let started = sessions
        .start_session(
            StartSessionCommand::for_test(project_id.clone(), chat_id.clone(), "binding-test")
                .revision(initial.projection_revision)
                .intent_str("intent-start")
                .digest(binding_digest.clone())
                .now(now_millis),
        )
        .await
        .unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let lease = sessions
        .activate_session(ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::parse("intent-activate").unwrap(),
            runtime_epoch: epoch,
            artifact_digest: artifact_digest.clone(),
            now_millis: now_millis + 1,
        })
        .await
        .unwrap();
    let capabilities = sage_acp_core::test_support::default_capabilities();
    let external_session = ExternalId::new("external", "external-session").unwrap();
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
        now_millis,
        publisher,
        journal,
        journal_task,
        scheduler,
        sessions,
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
    sage_acp_store::insert_project_row(&transaction, &project_id, "Project", now).unwrap();
    sage_acp_store::insert_root(&transaction, &project_id, &root_id, &root, 0).unwrap();
    sage_acp_store::seed_empty_project(&transaction, &project_id, Some(&root_id), now).unwrap();
    sage_acp_store::seed_chat_in(&transaction, &project_id, None, now).unwrap();
    transaction.commit().db().unwrap();
    project_id
}
