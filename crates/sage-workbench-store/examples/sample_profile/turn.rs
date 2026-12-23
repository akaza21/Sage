use rusqlite::OptionalExtension as _;
use sage_acp_core::Prompt;
use sage_acp_protocol::contract::{
    ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RequiredText,
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
};
use sage_acp_protocol::intent::{BindingId, CapabilitySnapshotV1, ExternalId, NormalizedPayload};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason};
use sage_acp_protocol::permissions::PermissionIntent;
use sage_acp_store::{
    AcpStore as _, ActivateSessionCommand, AdapterInboundBatchCommand, AdapterInboundEvent,
    AdapterStoreOwner, CloseSessionCommand, CompleteActivationCommand, DatabaseAcpStore,
    EncodedItemPayload, FinalizeCloseCommand, ItemIngressCommand, PrepareTurnCommand,
    SendObservation, StartSessionCommand, StoreMutation, StoreMutationResult, TurnMutationCommand,
    TurnTerminalReasonCommand, chat_projection_revision, hex_digest,
};
use sage_db::database::Database;
use serde_json::{Value, json};

use crate::profile::Outcome;

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

pub(crate) struct LiveTurn {
    store: DatabaseAcpStore,
    owner: AdapterStoreOwner,
    seen: ProjectionRevision,
}

impl LiveTurn {
    pub(crate) fn start(
        database: &Database,
        project: &str,
        chat: &str,
        prompt: &str,
        now_millis: i64,
    ) -> Outcome<Self> {
        let revision =
            chat_projection_revision(database, project, chat)?.ok_or("no such thread")?;
        let mut store = DatabaseAcpStore::new(database.clone());
        let project_id = SageProjectId::parse(project)?;
        let chat_id = SageChatId::parse(chat)?;
        let binding_digest = hex_digest(b"sample binding");
        let artifact_digest = hex_digest(b"sample artifact");

        let seen = ProjectionRevision::new(u64::try_from(revision)?)?;

        let (seen, session_id, runtime_epoch) =
            if let Some((session_id, epoch)) = session_to_continue(database, project, chat)? {
                (seen, session_id, epoch)
            } else {
                let (seen, started) = commit(
                    &mut store,
                    StoreMutation::StartSession(StartSessionCommand {
                        project_id: project_id.clone(),
                        chat_id: chat_id.clone(),
                        expected_projection_revision: seen,
                        client_intent_id: ClientIntentId::new(),
                        binding_id: BindingId::new("bindingId", "codex-app-server")?,
                        binding_digest: binding_digest.clone(),
                        harness_version: None,
                        model_id: None,
                        now_millis,
                    }),
                )?;
                let StoreMutationResult::Session(session) = started else {
                    return Err("the store did not start a session".into());
                };
                (seen, session.session_id, RuntimeEpoch::new(1)?)
            };
        commit(
            &mut store,
            StoreMutation::ActivateSession(ActivateSessionCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision: seen,
                client_intent_id: ClientIntentId::new(),
                session_id: session_id.clone(),
                runtime_epoch,
                artifact_digest: artifact_digest.clone(),
                now_millis,
            }),
        )?;
        let external_session_id = ExternalId::new("externalSessionId", session_id.as_str())?;
        let capabilities: CapabilitySnapshotV1 = serde_json::from_str(CAPABILITIES)?;
        let (seen, _) = commit(
            &mut store,
            StoreMutation::CompleteActivation(CompleteActivationCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                binding_digest: binding_digest.clone(),
                artifact_digest,
                external_session_id: external_session_id.clone(),
                capabilities_json: serde_json::to_string(&capabilities)?,
                now_millis,
            }),
        )?;
        let (_, prepared) = commit(
            &mut store,
            StoreMutation::PrepareTurn(PrepareTurnCommand {
                project_id: project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                expected_projection_revision: seen,
                client_intent_id: ClientIntentId::new(),
                prompt: Prompt::new("prompt", prompt)?,
                now_millis,
            }),
        )?;
        let StoreMutationResult::Prepared(prepared) = prepared else {
            return Err("the store did not prepare a turn".into());
        };
        let owner = AdapterStoreOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
            turn_id: prepared.turn_id,
            binding_digest,
            external_session_id,
        };
        let command = |expected_revision: EntityRevision| TurnMutationCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch,
            turn_id: owner.turn_id.clone(),
            expected_revision,
            now_millis,
        };
        let (_, sending) = commit(
            &mut store,
            StoreMutation::BeginSend(command(prepared.turn_revision)),
        )?;
        let StoreMutationResult::Turn(sending) = sending else {
            return Err("the store did not send the turn".into());
        };
        let (seen, _) = commit(
            &mut store,
            StoreMutation::ObserveSend {
                command: command(sending.revision),
                observation: SendObservation::Correlated,
                terminal_reason: None,
            },
        )?;
        Ok(Self { store, owner, seen })
    }

    pub(crate) fn finish(mut self, state: TurnState, now_millis: i64) -> Outcome<()> {
        let payload: NormalizedPayload = serde_json::from_value(
            json!({ "kind": "text", "payload": { "text": "I changed two files and the tests pass." } }),
        )?;
        let encoded = EncodedItemPayload::encode(&payload)?;
        let mut events = vec![
            AdapterInboundEvent::Item(ItemIngressCommand {
                project_id: self.owner.project_id.clone(),
                chat_id: self.owner.chat_id.clone(),
                session_id: self.owner.session_id.clone(),
                turn_id: self.owner.turn_id.clone(),
                runtime_epoch: self.owner.runtime_epoch,
                external_item_id: ExternalId::new("externalItemId", "answer")?,
                activity_id: None,
                payload,
                payload_digest: encoded.digest().to_owned(),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                now_millis,
                encoded_payload: None,
            }),
            AdapterInboundEvent::Turn {
                state,
                native_turn_id: None,
                now_millis,
            },
        ];
        if state == TurnState::Failed {
            events.push(AdapterInboundEvent::TerminalReason(
                TurnTerminalReasonCommand {
                    reason: TurnTerminalReason::HarnessExited,
                    message: Some("The agent stopped unexpectedly.".to_owned()),
                    remediation: None,
                    resets_at_ms: None,
                    now_millis,
                },
            ));
        }
        self.receive(events)?;
        let close = CloseSessionCommand {
            project_id: self.owner.project_id,
            chat_id: self.owner.chat_id,
            expected_projection_revision: self.seen,
            client_intent_id: ClientIntentId::new(),
            session_id: self.owner.session_id,
            runtime_epoch: self.owner.runtime_epoch,
            now_millis,
        };
        commit(&mut self.store, StoreMutation::CloseSession(close.clone()))?;
        commit(
            &mut self.store,
            StoreMutation::FinalizeClose(FinalizeCloseCommand { request: close }),
        )?;
        Ok(())
    }

    pub(crate) fn ask(mut self, request: Value, now_millis: i64) -> Outcome<()> {
        let payload: NormalizedPayload =
            serde_json::from_value(json!({ "kind": "permissionRequest", "payload": request }))?;
        let encoded = EncodedItemPayload::encode(&payload)?;
        let request_id = SageServerRequestId::new();
        let intent = PermissionIntent {
            external_request_id: ExternalId::new("externalRequestId", request_id.as_str())?,
            request_id,
            project_id: self.owner.project_id.clone(),
            chat_id: self.owner.chat_id.clone(),
            session_id: self.owner.session_id.clone(),
            turn_id: self.owner.turn_id.clone(),
            runtime_epoch: self.owner.runtime_epoch,
            binding_digest: self.owner.binding_digest.clone(),
            kind: RequiredText::new("kind", "permission")?,
            payload_digest: encoded.digest().to_owned(),
            normalized_payload_digest: encoded.digest().to_owned(),
            normalized_payload_json: encoded.json().to_owned(),
        };
        self.receive(vec![AdapterInboundEvent::PermissionRequest {
            intent,
            now_millis,
        }])
    }

    fn receive(&mut self, events: Vec<AdapterInboundEvent>) -> Outcome<()> {
        let batch = AdapterInboundBatchCommand::new(self.owner.clone(), 1, 1, events)?;
        (self.seen, _) = commit(&mut self.store, StoreMutation::AdapterInboundBatch(batch))?;
        Ok(())
    }
}

fn session_to_continue(
    database: &Database,
    project: &str,
    chat: &str,
) -> Outcome<Option<(SageAgentSessionId, RuntimeEpoch)>> {
    let found: Option<(String, i64)> = database
        .connection()
        .query_row(
            "SELECT h.session_id,COALESCE(MAX(e.runtime_epoch),0)+1 FROM chat_session_heads h
             LEFT JOIN session_runtime_epochs e ON e.session_id=h.session_id
             WHERE h.project_id=?1 AND h.chat_id=?2 GROUP BY h.session_id",
            [project, chat],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    found
        .map(|(id, epoch)| {
            Ok((
                SageAgentSessionId::parse(id)?,
                RuntimeEpoch::new(u64::try_from(epoch)?)?,
            ))
        })
        .transpose()
}

fn commit(
    store: &mut DatabaseAcpStore,
    mutation: StoreMutation,
) -> Outcome<(ProjectionRevision, StoreMutationResult)> {
    let committed = store.commit(&[mutation])?;
    let result = committed.results.into_iter().next();
    Ok((
        committed.projection_revision,
        result.ok_or("the store returned no result")?,
    ))
}
