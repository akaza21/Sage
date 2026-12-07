use std::sync::{Arc, Mutex};

use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectionRevision, RequiredText, RuntimeEpoch, SafeText,
        SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
    },
    intent::{BindingId, ExternalId, ModelId},
    lifecycle::{DeliveryState, ServerRequestState, SessionState, TurnState},
    permissions::PermissionIntent,
};
use sage_acp_store::store::{
    AcpStore, ActivateSessionCommand, AdapterInboundBatchCommand, AdapterInboundEvent,
    AdapterStoreOwner, CloseSessionCommand, CompleteActivationCommand, FailActivationCommand,
    FinalizeCloseCommand, RequestStateCommand, StartSessionCommand, StoreCommit, StoreError,
    StoreMutation, TurnMutationCommand,
};

use super::{JournalHandle, JournalLane};

struct RecordingStore(Arc<Mutex<Vec<&'static str>>>);

impl AcpStore for RecordingStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        let [mutation] = batch else {
            return Err(StoreError::BatchShape);
        };
        self.0.lock().unwrap().push(kind(mutation));
        Ok(StoreCommit {
            projection_revision: ProjectionRevision::ZERO,
            results: Vec::new(),
        })
    }
}

#[test]
fn every_standalone_durable_family_crosses_the_single_journal_actor() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let committed = Arc::new(Mutex::new(Vec::new()));
        let (handle, runner) = JournalHandle::new(RecordingStore(Arc::clone(&committed)));
        let tickets: Vec<_> = admitted_mutations()
            .into_iter()
            .map(|mutation| handle.enqueue_one(JournalLane::Data, mutation, 0).unwrap())
            .collect();
        handle.close_when_drained();
        runner.spawn().await.unwrap();
        for ticket in tickets {
            ticket.committed().await.unwrap();
        }
        assert_eq!(
            *committed.lock().unwrap(),
            [
                "startSession",
                "activateSession",
                "completeActivation",
                "failActivation",
                "turnTerminal",
                "closeSession",
                "finalizeClose",
                "receivePermission",
                "requestState",
                "adapterInboundBatch",
                "recoverAfterRestart",
            ]
        );
    });
}

fn admitted_mutations() -> Vec<StoreMutation> {
    let project = SageProjectId::parse("project-one").unwrap();
    let chat = SageChatId::parse("chat-one").unwrap();
    let session = SageAgentSessionId::parse("session-one").unwrap();
    let turn = SageTurnId::parse("turn-one").unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let close = CloseSessionCommand {
        project_id: project.clone(),
        chat_id: chat.clone(),
        expected_projection_revision: ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::parse("close-one").unwrap(),
        session_id: session.clone(),
        runtime_epoch: epoch,
        now_millis: 1,
    };
    let permission = permission(&project, &chat, &session, &turn, epoch);
    vec![
        StoreMutation::StartSession(StartSessionCommand {
            project_id: project.clone(),
            chat_id: chat.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("start-one").unwrap(),
            binding_id: BindingId::new("binding", "fixture").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: Some(SafeText::new("version", "1.0.0").unwrap()),
            model_id: Some(ModelId::new("model", "fixture").unwrap()),
            now_millis: 1,
        }),
        StoreMutation::ActivateSession(ActivateSessionCommand {
            project_id: project.clone(),
            chat_id: chat.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("activate-one").unwrap(),
            session_id: session.clone(),
            runtime_epoch: epoch,
            artifact_digest: "b".repeat(64),
            now_millis: 1,
        }),
        StoreMutation::CompleteActivation(CompleteActivationCommand {
            project_id: project.clone(),
            chat_id: chat.clone(),
            session_id: session.clone(),
            runtime_epoch: epoch,
            binding_digest: "a".repeat(64),
            artifact_digest: "b".repeat(64),
            external_session_id: ExternalId::new("external", "external-session").unwrap(),
            capabilities_json: "{}".into(),
            now_millis: 1,
        }),
        StoreMutation::FailActivation(FailActivationCommand {
            project_id: project.clone(),
            chat_id: chat.clone(),
            session_id: session.clone(),
            runtime_epoch: epoch,
            binding_digest: "a".repeat(64),
            artifact_digest: "b".repeat(64),
            terminal: SessionState::Failed,
            exit_kind: RequiredText::new("exit", "fixture").unwrap(),
            now_millis: 1,
        }),
        StoreMutation::TurnTerminal {
            command: turn_command(&project, &chat, &session, &turn, epoch),
            terminal: TurnState::Cancelled,
            delivery: DeliveryState::NotWritten,
        },
        StoreMutation::CloseSession(close.clone()),
        StoreMutation::FinalizeClose(FinalizeCloseCommand { request: close }),
        StoreMutation::ReceivePermission {
            intent: permission.clone(),
            now_millis: 1,
        },
        StoreMutation::RequestState(RequestStateCommand {
            project_id: project.clone(),
            chat_id: chat.clone(),
            session_id: session.clone(),
            turn_id: turn.clone(),
            runtime_epoch: epoch,
            request_id: permission.request_id,
            state: ServerRequestState::DeclinePending,
            kept_answers: None,
            now_millis: 1,
        }),
        StoreMutation::AdapterInboundBatch(
            AdapterInboundBatchCommand::new(
                AdapterStoreOwner {
                    project_id: project.clone(),
                    chat_id: chat.clone(),
                    session_id: session.clone(),
                    runtime_epoch: epoch,
                    turn_id: turn.clone(),
                    binding_digest: "a".repeat(64),
                    external_session_id: ExternalId::new("external", "external-session").unwrap(),
                },
                1,
                1,
                vec![AdapterInboundEvent::Turn {
                    state: TurnState::Running,
                    native_turn_id: None,
                    now_millis: 1,
                }],
            )
            .unwrap(),
        ),
        StoreMutation::RecoverAfterRestart { now_millis: 1 },
    ]
}

fn permission(
    project: &SageProjectId,
    chat: &SageChatId,
    session: &SageAgentSessionId,
    turn: &SageTurnId,
    epoch: RuntimeEpoch,
) -> PermissionIntent {
    PermissionIntent {
        request_id: SageServerRequestId::parse("request-one").unwrap(),
        project_id: project.clone(),
        chat_id: chat.clone(),
        session_id: session.clone(),
        turn_id: turn.clone(),
        runtime_epoch: epoch,
        binding_digest: "a".repeat(64),
        external_request_id: ExternalId::new("external", "request-one").unwrap(),
        kind: RequiredText::new("kind", "permission").unwrap(),
        payload_digest: "c".repeat(64),
        normalized_payload_digest: "d".repeat(64),
        normalized_payload_json: "{}".into(),
    }
}

fn turn_command(
    project: &SageProjectId,
    chat: &SageChatId,
    session: &SageAgentSessionId,
    turn: &SageTurnId,
    epoch: RuntimeEpoch,
) -> TurnMutationCommand {
    TurnMutationCommand {
        project_id: project.clone(),
        chat_id: chat.clone(),
        session_id: session.clone(),
        runtime_epoch: epoch,
        turn_id: turn.clone(),
        expected_revision: EntityRevision::ZERO,
        now_millis: 1,
    }
}

fn kind(mutation: &StoreMutation) -> &'static str {
    match mutation {
        StoreMutation::StartSession(_) => "startSession",
        StoreMutation::ActivateSession(_) => "activateSession",
        StoreMutation::CompleteActivation(_) => "completeActivation",
        StoreMutation::FailActivation(_) => "failActivation",
        StoreMutation::TurnTerminal { .. } => "turnTerminal",
        StoreMutation::CloseSession(_) => "closeSession",
        StoreMutation::FinalizeClose(_) => "finalizeClose",
        StoreMutation::ReceivePermission { .. } => "receivePermission",
        StoreMutation::RequestState(_) => "requestState",
        StoreMutation::AdapterInboundBatch(_) => "adapterInboundBatch",
        StoreMutation::RecoverAfterRestart { .. } => "recoverAfterRestart",
        StoreMutation::RecoverRuntimeAfterZero(_) => "recoverRuntimeAfterZero",
        _ => "legacy",
    }
}
