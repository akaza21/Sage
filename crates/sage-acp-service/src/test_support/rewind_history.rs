use sage_acp_core::Prompt;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_protocol::{
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef,
    },
    lifecycle::{ItemLifecycle, TurnState},
    session_control::ConversationTarget,
};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, FilePairCommand,
    ItemIngressCommand, PrepareTurnCommand, SendObservation, StoreError, TurnMutationCommand,
    apply_adapter_inbound_batch, begin_send, hex_digest, prepare_turn, record_send_observation,
};
use sage_acp_store::{record_native_turn, rewind_target};

pub struct History {
    pub fixture: super::turn_undo_fixture::Fixture,
    pub turns: Vec<SageTurnId>,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        let fixture = super::turn_undo_fixture::Fixture::new();
        fixture.run();
        Self {
            fixture,
            turns: Vec::new(),
        }
    }

    pub fn turn(&mut self, prompt: Prompt, steer: Option<&str>) {
        self.turn_with_native(prompt, steer, None);
    }

    pub fn turn_with_native(&mut self, prompt: Prompt, steer: Option<&str>, native: Option<&str>) {
        self.record_turn(prompt, steer, native, None);
    }

    pub fn turn_editing(&mut self, file: &SafeResourceRef, edits: &[(&str, &str)], left: &str) {
        let prompt = Prompt::new("prompt", "edit it").unwrap();
        self.record_turn(prompt, None, None, Some((file, edits, Some(left))));
    }

    pub fn turn_with_command(&mut self, file: &SafeResourceRef, change: (&str, &str)) {
        let prompt = Prompt::new("prompt", "run it").unwrap();
        self.record_turn(prompt, None, None, Some((file, &[change], None)));
    }

    fn record_turn(
        &mut self,
        prompt: Prompt,
        steer: Option<&str>,
        native: Option<&str>,
        edited: Option<Edited<'_>>,
    ) {
        let fixture = &self.fixture;
        let session_id = SageAgentSessionId::parse("session-a").unwrap();
        let runtime_epoch = RuntimeEpoch::new(fixture.epoch() as u64).unwrap();
        let expected_projection_revision = fixture.revision();
        let mut connection = fixture.database.connection();
        let prepared = prepare_turn(
            &mut connection,
            PrepareTurnCommand {
                project_id: fixture.project.clone(),
                chat_id: fixture.chat.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                project_generation: ProjectGeneration::new(1).unwrap(),
                expected_projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt,
                now_millis: 10,
            },
        )
        .unwrap();
        begin_send(
            &mut connection,
            TurnMutationCommand {
                project_id: fixture.project.clone(),
                chat_id: fixture.chat.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                turn_id: prepared.turn_id.clone(),
                expected_revision: prepared.turn_revision,
                now_millis: 11,
            },
        )
        .unwrap();
        let binding_digest = connection
            .query_row(
                "SELECT binding_digest FROM agent_sessions WHERE id='session-a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let owner = AdapterStoreOwner {
            project_id: fixture.project.clone(),
            chat_id: fixture.chat.clone(),
            session_id,
            runtime_epoch,
            turn_id: prepared.turn_id.clone(),
            binding_digest,
            external_session_id: ExternalId::new("externalSessionId", "thread-a").unwrap(),
        };
        let mut events = vec![AdapterInboundEvent::Turn {
            state: TurnState::Running,
            native_turn_id: native.map(|id| ExternalId::new("nativeTurnId", id).unwrap()),
            now_millis: 12,
        }];
        if let Some(steer) = steer {
            let payload = NormalizedPayload::UserPrompt {
                text: SafeText::new("text", steer).unwrap(),
            };
            let payload_digest = hex_digest(&serde_json::to_vec(&payload).unwrap());
            events.push(AdapterInboundEvent::Item(ItemIngressCommand {
                encoded_payload: None,
                project_id: owner.project_id.clone(),
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch,
                turn_id: owner.turn_id.clone(),
                external_item_id: ExternalId::new(
                    "steer",
                    format!("accepted-steer-{}", owner.turn_id.as_str()),
                )
                .unwrap(),
                activity_id: None,
                payload,
                payload_digest,
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                now_millis: 13,
            }));
        }
        if let Some((file, edits, left)) = edited {
            for (index, (old, new)) in edits.iter().enumerate() {
                events.extend(edit(&owner, index, file, (old, new), left.is_none()));
            }
            events.extend(left.map(|left| AdapterInboundEvent::AgentWrite {
                resource: file.clone(),
                digest: Some(<sha2::Sha256 as sha2::Digest>::digest(left).into()),
                now_millis: 13,
            }));
        }
        events.push(AdapterInboundEvent::Turn {
            state: TurnState::Completed,
            native_turn_id: None,
            now_millis: 14,
        });
        apply_adapter_inbound_batch(
            &mut connection,
            AdapterInboundBatchCommand::new(owner, 1024, 4096, events).unwrap(),
        )
        .unwrap();
        self.turns.push(prepared.turn_id);
    }

    pub fn unwritten(&mut self, prompt: Prompt) {
        let fixture = &self.fixture;
        let runtime_epoch = RuntimeEpoch::new(fixture.epoch() as u64).unwrap();
        let expected_projection_revision = fixture.revision();
        let mut connection = fixture.database.connection();
        let prepared = prepare_turn(
            &mut connection,
            PrepareTurnCommand {
                project_id: fixture.project.clone(),
                chat_id: fixture.chat.clone(),
                session_id: SageAgentSessionId::parse("session-a").unwrap(),
                runtime_epoch,
                project_generation: ProjectGeneration::new(1).unwrap(),
                expected_projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt,
                now_millis: 20,
            },
        )
        .unwrap();
        record_send_observation(
            &mut connection,
            TurnMutationCommand {
                project_id: fixture.project.clone(),
                chat_id: fixture.chat.clone(),
                session_id: SageAgentSessionId::parse("session-a").unwrap(),
                runtime_epoch,
                turn_id: prepared.turn_id.clone(),
                expected_revision: prepared.turn_revision,
                now_millis: 21,
            },
            SendObservation::ProcessLost,
        )
        .unwrap();
        self.turns.push(prepared.turn_id);
    }

    pub fn target(&self, index: usize) -> Result<ConversationTarget, StoreError> {
        rewind_target(
            &self.fixture.database.connection(),
            self.fixture.project.as_str(),
            self.fixture.chat.as_str(),
            "session-a",
            self.turns[index].as_str(),
        )
    }

    pub fn historical_turn(&mut self, prompt: Prompt, native: Option<&str>) {
        let turn = SageTurnId::new();
        self.fixture.turn(turn.as_str(), self.turns.len() as i64);
        let payload =
            serde_json::json!({"kind":"text","payload":prompt.user_payload()}).to_string();
        let epoch = RuntimeEpoch::new(self.fixture.epoch() as u64).unwrap();
        let mut connection = self.fixture.database.connection();
        connection.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
             origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,'session-a',?1,?4,0,'primary','text','completed',?5,?6,?7,0,1,1,1)",
            sage_db::rusqlite::params![turn.as_str(), self.fixture.project.as_str(), self.fixture.chat.as_str(),
                epoch.get() as i64, payload, payload.len() as i64, hex_digest(payload.as_bytes())]).unwrap();
        if let Some(native) = native {
            let owner = AdapterStoreOwner {
                project_id: self.fixture.project.clone(),
                chat_id: self.fixture.chat.clone(),
                session_id: SageAgentSessionId::parse("session-a").unwrap(),
                runtime_epoch: epoch,
                turn_id: turn.clone(),
                binding_digest: String::new(),
                external_session_id: ExternalId::new("externalSessionId", "thread-a").unwrap(),
            };
            let tx = connection.transaction().unwrap();
            record_native_turn(
                &tx,
                &owner,
                &ExternalId::new("nativeTurnId", native).unwrap(),
                15,
            )
            .unwrap();
            tx.commit().unwrap();
        }
        self.turns.push(turn);
    }
}

type Edited<'a> = (
    &'a SafeResourceRef,
    &'a [(&'a str, &'a str)],
    Option<&'a str>,
);

fn edit(
    owner: &AdapterStoreOwner,
    index: usize,
    file: &SafeResourceRef,
    (old, new): (&str, &str),
    by_command: bool,
) -> [AdapterInboundEvent; 2] {
    let PairAdmission::Admitted {
        old_bytes,
        new_bytes,
        digest,
    } = admit_pair(old, new)
    else {
        panic!("test edits stay under the diff limits");
    };
    let payload = NormalizedPayload::file_admitted(
        FileChangeFacts {
            resource: SafeResourceLocation::Resource {
                resource: file.clone(),
            },
            summary: SafeText::new("fileSummary", "Updated a file").unwrap(),
            additions: None,
            deletions: None,
            operation: FileChangeOperation::Updated,
        },
        0,
        (old_bytes as u64, new_bytes as u64),
        digest,
    )
    .found_by_command(by_command);
    let external_item_id =
        ExternalId::new("edit", format!("edit-{index}-{}", owner.turn_id.as_str())).unwrap();
    [
        AdapterInboundEvent::Item(ItemIngressCommand {
            encoded_payload: None,
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            turn_id: owner.turn_id.clone(),
            external_item_id: external_item_id.clone(),
            activity_id: None,
            payload_digest: hex_digest(&serde_json::to_vec(&payload).unwrap()),
            payload,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            now_millis: 13,
        }),
        AdapterInboundEvent::FilePair(FilePairCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            turn_id: owner.turn_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            external_item_id,
            old_text: old.to_owned(),
            new_text: new.to_owned(),
            now_millis: 13,
        }),
    ]
}

pub fn quoted_prompt() -> Prompt {
    let contexts = serde_json::from_value(serde_json::json!([{
        "kind":"transcriptQuote","ordinal":1,"sourceTurnId":"prior-turn",
        "sourceItemId":"answer","text":"quoted answer","comment":"Why?",
        "startOffset":0,"endOffset":13
    }]))
    .unwrap();
    crate::attached_context::effective_prompt(&Prompt::new("prompt", "Explain").unwrap(), &contexts)
        .unwrap()
}

pub fn file_prompt() -> Prompt {
    use sage_acp_core::{Resource, Resources};
    let mut prompt = quoted_prompt();
    prompt.resources = Resources(std::sync::Arc::new(vec![Resource {
        id: "attachment".into(),
        name: "context.txt".into(),
        bytes: b"snapshot-only\n".to_vec(),
    }]));
    prompt
}
