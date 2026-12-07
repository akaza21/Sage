use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

mod engine;

use super::{ChatCreateStore, ProjectCreateStore, WorkbenchStore};
use crate::service::AcpService;
use sage_acp_protocol::{
    contract::{ClientIntentId, RuntimeEpoch, SageChatId, SageProjectId},
    intent::BindingId,
    scheduler::RuntimeOwner,
};
use sage_acp_store::store::{ActivateSessionCommand, StartSessionCommand};

pub async fn seat_ready_session(
    service: &AcpService,
    project_id: SageProjectId,
    chat_id: SageChatId,
    label: &str,
) -> RuntimeOwner {
    seat_ready_session_with(service, project_id, chat_id, label, test_capabilities()).await
}

pub async fn seat_ready_session_with(
    service: &AcpService,
    project_id: SageProjectId,
    chat_id: SageChatId,
    label: &str,
    capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1,
) -> RuntimeOwner {
    let revision = service
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    let started = service
        .lane_at(0)
        .sessions
        .start_session(StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", format!("{label}-recovery")).unwrap(),
            binding_digest: "31".repeat(32),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let mut lease = service
        .lane_at(0)
        .sessions
        .activate_session(ActivateSessionCommand {
            project_id,
            chat_id,
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: started.session_id,
            runtime_epoch: owner.runtime_epoch,
            artifact_digest: "32".repeat(32),
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    lease
        .complete_activation(sage_acp_store::store::CompleteActivationCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            binding_digest: "31".repeat(32),
            artifact_digest: "32".repeat(32),
            external_session_id: sage_acp_protocol::intent::ExternalId::new(
                "session",
                format!("{label}-external"),
            )
            .unwrap(),
            capabilities_json: serde_json::to_string(&capabilities).unwrap(),
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    drop(lease);
    owner
}

#[derive(Clone, Copy)]
pub enum OperationFailure {
    Send,
    Cancel,
    CloseEffect,
    Shutdown,
    SignIn,
}

#[derive(Default)]
pub struct OperationTrace {
    pub send: usize,
    pub cancel: usize,
    pub close: usize,
    pub shutdown: usize,
}

pub struct SuccessfulShutdownRecovery(pub u64);

impl sage_acp_runtime::RuntimeShutdownRecovery for SuccessfulShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::process::ZeroProcessToken, sage_acp_runtime::HostError> {
        Ok(sage_acp_core::process::ZeroProcessToken::for_test(self.0))
    }
}

pub struct BlockingShutdownRecovery {
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
    pub epoch: u64,
}

pub struct BlockingCloseRecovery {
    pub attempts: usize,
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
}

pub struct BlockingPrepareRecovery {
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
}

impl sage_acp_runtime::RuntimeShutdownRecovery for BlockingShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::process::ZeroProcessToken, sage_acp_runtime::HostError> {
        self.entered
            .send(())
            .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
        Ok(sage_acp_core::process::ZeroProcessToken::for_test(
            self.epoch,
        ))
    }
}

pub type TerminalListing = Result<sage_acp_core::goal::NativeRpcReply, sage_acp_runtime::HostError>;

#[derive(Default)]
pub struct TestRuntime {
    pub script: Option<(OperationFailure, Arc<std::sync::Mutex<OperationTrace>>)>,
    pub blocking_close: Option<BlockingCloseRecovery>,
    pub blocking_prepare: Option<BlockingPrepareRecovery>,
    pub pending_steer: Option<Arc<Mutex<Option<sage_acp_runtime::SteerCompletionSink>>>>,
    pub steer_attempts: Option<Arc<AtomicUsize>>,
    pub pending_native: Option<Arc<Mutex<Option<sage_acp_runtime::NativeRpcCompletionSink>>>>,
    pub terminals: Option<Arc<Mutex<TerminalListing>>>,
}

impl TestRuntime {
    pub fn scripted(
        failure: OperationFailure,
        trace: Arc<std::sync::Mutex<OperationTrace>>,
    ) -> Self {
        Self {
            script: Some((failure, trace)),
            blocking_close: None,
            blocking_prepare: None,
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }

    pub fn blocking_close(entered: SyncSender<()>, release: Receiver<()>) -> Self {
        Self {
            script: None,
            blocking_close: Some(BlockingCloseRecovery {
                attempts: 0,
                entered,
                release: Mutex::new(release),
            }),
            blocking_prepare: None,
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }

    pub fn blocking_prepare(entered: SyncSender<()>, release: Receiver<()>) -> Self {
        Self {
            script: None,
            blocking_close: None,
            blocking_prepare: Some(BlockingPrepareRecovery {
                entered,
                release: Mutex::new(release),
            }),
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }

    pub fn delayed_first_steer(
        pending: Arc<Mutex<Option<sage_acp_runtime::SteerCompletionSink>>>,
        attempts: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            script: Some((
                OperationFailure::Cancel,
                Arc::new(Mutex::new(OperationTrace::default())),
            )),
            pending_steer: Some(pending),
            steer_attempts: Some(attempts),
            ..Self::default()
        }
    }
}

pub fn test_capabilities() -> sage_acp_protocol::intent::CapabilitySnapshotV1 {
    sage_acp_protocol::intent::CapabilitySnapshotV1 {
        schema_version: sage_acp_protocol::contract::SchemaVersionV1,
        protocol_version: sage_acp_protocol::contract::RequiredText::new("protocol", "1").unwrap(),
        new_session: true,
        resume_session: false,
        load_session: false,
        close_session: true,
        prompt: true,
        cancel: true,
        rewind: sage_acp_protocol::intent::RewindCapability::latest_fork(false),
        native_session_compact: false,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: false,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: false,
        model_change_during_turn: false,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: false,
        prompt_images: false,
        config_count: 0,
    }
}

pub struct RetryingShutdownRecovery {
    pub attempts: Arc<AtomicUsize>,
    pub epoch: u64,
}

impl sage_acp_runtime::RuntimeShutdownRecovery for RetryingShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::process::ZeroProcessToken, sage_acp_runtime::HostError> {
        if self.attempts.fetch_add(1, Ordering::AcqRel) == 0 {
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        } else {
            Ok(sage_acp_core::process::ZeroProcessToken::for_test(
                self.epoch,
            ))
        }
    }
}

pub async fn ready_runtime_fixture(label: &str) -> (AcpService, RuntimeOwner) {
    ready_runtime_fixture_with(label, test_capabilities()).await
}

pub async fn ready_runtime_fixture_with(
    label: &str,
    capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1,
) -> (AcpService, RuntimeOwner) {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let bootstrap = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(project.id).unwrap();
    let parent = bootstrap.active_tab_id.unwrap();
    let chat = if label.starts_with("side-") {
        database
            .create_chat_with_parent(
                project_id.as_str(),
                &sage_domain::chat::ProjectLayoutRequest {
                    project_id: project_id.as_str().to_owned(),
                    tabs: bootstrap.tabs,
                    active_tab_id: Some(parent.clone()),
                    selected_root_id: bootstrap.selected_root_id,
                    selected_resource: bootstrap.selected_resource,
                },
                Some(&parent),
            )
            .unwrap()
    } else {
        parent
    };
    let chat_id = SageChatId::parse(chat).unwrap();
    let service = AcpService::new(database).unwrap();
    let owner = seat_ready_session_with(&service, project_id, chat_id, label, capabilities).await;
    (service, owner)
}

pub fn assert_recovered_runtime_is_cold(service: &AcpService, owner: &RuntimeOwner) {
    let page = service
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap();
    let session = page
        .sessions
        .as_slice()
        .iter()
        .find(|session| session.id == owner.session_id)
        .unwrap();
    assert_eq!(
        session.state,
        sage_acp_protocol::lifecycle::SessionState::Failed
    );
    assert_eq!(
        session.residency,
        sage_acp_protocol::lifecycle::Residency::Cold
    );
}

pub fn prepare_turn(owner: &RuntimeOwner) -> sage_acp_store::store::PrepareTurnCommand {
    sage_acp_store::store::PrepareTurnCommand {
        project_id: owner.project_id.clone(),
        project_generation: sage_acp_protocol::contract::ProjectGeneration::new(1).unwrap(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::new(),
        prompt: crate::transcript_quote::Prompt::new("prompt", "no replay").unwrap(),
        now_millis: sage_core::time::now_millis(),
    }
}
