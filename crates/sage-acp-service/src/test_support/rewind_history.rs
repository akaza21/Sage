use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{ClientIntentId, ProjectGeneration, SafeText, SageTurnId},
    file_diff::{PairAdmission, admit_pair},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef,
    },
    lifecycle::{ItemLifecycle, TurnState},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, FilePairCommand,
    ItemIngressCommand, PrepareTurnCommand, TurnMutationCommand, apply_adapter_inbound_batch,
    begin_send, hex_digest, prepare_turn,
};

pub struct History {
    pub fixture: super::turn_undo_fixture::Fixture,
    pub turns: Vec<SageTurnId>,
}

impl History {
    pub fn turn(&mut self, prompt: &str) {
        self.record_turn(prompt, None);
    }

    pub fn turn_editing(&mut self, file: &SafeResourceRef, edits: &[(&str, &str)], left: &str) {
        self.record_turn("edit it", Some((file, edits, Some(left))));
    }

    pub fn turn_with_command(&mut self, file: &SafeResourceRef, change: (&str, &str)) {
        self.record_turn("run it", Some((file, &[change], None)));
    }

    fn record_turn(&mut self, prompt: &str, edited: Option<Edited<'_>>) {
        let fixture = &self.fixture;
        let RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        } = fixture.owner();
        let expected_projection_revision = fixture.revision();
        let mut connection = fixture.database.connection();
        let prepared = prepare_turn(
            &mut connection,
            PrepareTurnCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                project_generation: ProjectGeneration::new(1).unwrap(),
                expected_projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt: Prompt::new("prompt", prompt).unwrap(),
                now_millis: 10,
            },
        )
        .unwrap();
        begin_send(
            &mut connection,
            TurnMutationCommand {
                project_id,
                chat_id,
                session_id,
                runtime_epoch,
                turn_id: prepared.turn_id.clone(),
                expected_revision: prepared.turn_revision,
                now_millis: 11,
            },
        )
        .unwrap();
        drop(connection);
        let owner = fixture.store_owner(&prepared.turn_id);
        let mut events = vec![AdapterInboundEvent::Turn {
            state: TurnState::Running,
            native_turn_id: None,
            now_millis: 12,
        }];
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
            &mut fixture.database.connection(),
            AdapterInboundBatchCommand::new(owner, 1024, 4096, events).unwrap(),
        )
        .unwrap();
        self.turns.push(prepared.turn_id);
    }

    pub fn historical_turn(&mut self, prompt: &str) {
        let turn = SageTurnId::new();
        self.fixture.turn(turn.as_str(), self.turns.len() as i64);
        let prompt = Prompt::new("prompt", prompt).unwrap();
        self.fixture.user_prompt(turn.as_str(), &prompt);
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
