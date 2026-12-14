use rusqlite::Connection;
use sage_acp_protocol::{
    contract::{ClientIntentId, ProjectionRevision, RuntimeEpoch, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
    scheduler::RuntimeOwner,
};

use super::super::{
    ActivateSessionCommand, AdapterInboundEvent, AdapterStoreOwner, CompleteActivationCommand,
    ItemIngressCommand, activate_session, adapter_batch::apply_adapter_inbound_batch,
    complete_activation, facts, load_chat_page, start_session,
};
use super::{Fixture, batch, capabilities, chat, fixture, migrated_fixture, project, setup, start};

pub fn item(owner: &AdapterStoreOwner, external: &str) -> ItemIngressCommand {
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", "adapter text").unwrap(),
        phase: None,
    };
    let json = serde_json::to_string(&payload).unwrap();
    ItemIngressCommand {
        encoded_payload: None,
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: owner.turn_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        external_item_id: ExternalId::new("external", external).unwrap(),
        activity_id: None,
        payload,
        payload_digest: facts::hex_digest(json.as_bytes()),
        lifecycle: ItemLifecycle::Completed,
        tool_state: None,
        now_millis: 6,
    }
}

pub fn child_item(owner: &AdapterStoreOwner, external: &str, child: &str) -> AdapterInboundEvent {
    let mut item = item(owner, external);
    item.payload = NormalizedPayload::Collaboration {
        label: SafeText::new("label", "Worker").unwrap(),
        message: None,
        receiver_labels: Default::default(),
        operation: Some(SafeText::new("operation", "started").unwrap()),
        agent_key: None,
        agent_keys: Default::default(),
        agent_states: Default::default(),
        model: None,
        reasoning_effort: None,
    };
    item.payload_digest =
        facts::hex_digest(serde_json::to_string(&item.payload).unwrap().as_bytes());
    item.lifecycle = ItemLifecycle::Started;
    AdapterInboundEvent::ChildThreadItem {
        item,
        child_thread_id: ExternalId::new("native child", child).unwrap(),
    }
}

pub fn binding(
    connection: &rusqlite::Connection,
    external: &str,
) -> (String, String, String, i64, String) {
    connection
        .query_row(
            "SELECT b.session_id,b.turn_id,b.item_id,b.runtime_epoch,b.native_child_thread_id
         FROM acp_child_thread_bindings b JOIN items i ON i.id=b.item_id
         WHERE i.external_item_id=?1",
            [external],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap()
}

pub fn running_turn() -> Fixture {
    let fixture = migrated_fixture();
    fixture
        .connection
        .execute_batch(
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,created_at,updated_at)
           VALUES('title-tab','project-one','chat','Chat: Prompt fallback',0,1,1);
         INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
           VALUES('project-one','chat-one','title-tab',1);
         UPDATE chats SET title='Chat: Prompt fallback',title_source='prompt',projection_revision=1;",
        )
        .unwrap();
    fixture
}

pub fn completed() -> Fixture {
    let mut fixture = running_turn();
    let reply = item(&fixture.owner, "final-answer");
    apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(
            &fixture.owner,
            vec![
                AdapterInboundEvent::Item(reply),
                AdapterInboundEvent::Turn {
                    native_turn_id: None,
                    state: TurnState::Completed,
                    now_millis: 7,
                },
            ],
        ),
    )
    .unwrap();
    fixture
}

pub fn activating() -> (
    Connection,
    RuntimeOwner,
    sage_acp_protocol::intent::CapabilitySnapshotV1,
    impl Fn(&mut rusqlite::Connection),
) {
    let mut connection = setup();
    let started = start_session(&mut connection, start(0, "catalog-start")).unwrap();
    let session_id = started.session_id;
    let epoch = RuntimeEpoch::new(1).unwrap();
    activate_session(
        &mut connection,
        ActivateSessionCommand {
            project_id: project(),
            chat_id: chat(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::parse("catalog-activate").unwrap(),
            session_id: session_id.clone(),
            runtime_epoch: epoch,
            artifact_digest: "d".repeat(64),
            now_millis: 2,
        },
    )
    .unwrap();
    let owner = RuntimeOwner {
        project_id: project(),
        chat_id: chat(),
        session_id: session_id.clone(),
        runtime_epoch: epoch,
    };
    let complete = move |connection: &mut rusqlite::Connection| {
        complete_activation(
            connection,
            CompleteActivationCommand {
                project_id: project(),
                chat_id: chat(),
                session_id: session_id.clone(),
                runtime_epoch: epoch,
                binding_digest: "a".repeat(64),
                artifact_digest: "d".repeat(64),
                external_session_id: ExternalId::new("external", "catalog-session").unwrap(),
                capabilities_json: capabilities(),
                now_millis: 3,
            },
        )
        .unwrap();
    };
    let negotiated = serde_json::from_str(&capabilities()).unwrap();
    (connection, owner, negotiated, complete)
}

pub fn snapshot_fixture() -> Fixture {
    let fixture = fixture();
    fixture
        .connection
        .pragma_update(None, "foreign_keys", true)
        .unwrap();
    fixture
}

pub fn pair_count(fixture: &Fixture) -> i64 {
    fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM acp_file_change_snapshots",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

pub fn projected_change(
    connection: &rusqlite::Connection,
) -> crate::projection::FileChangeProjection {
    load_chat_page(connection, project(), chat(), None)
        .unwrap()
        .turns
        .as_slice()
        .iter()
        .flat_map(|turn| turn.items.as_slice())
        .find_map(|item| match &item.content {
            crate::projection::ItemContent::FileChangeDiff { changes, .. } => {
                Some(changes.as_slice()[0].clone())
            }
            _ => None,
        })
        .expect("the file change is projected")
}

pub fn assert_reconciled(fixture: &Fixture) {
    let expected: (i64, i64) = fixture
        .connection
        .query_row(
            "SELECT COALESCE((SELECT SUM(payload_bytes) FROM items),0)
          + COALESCE((SELECT SUM(old_bytes+new_bytes) FROM acp_file_change_snapshots),0),
          COALESCE((SELECT SUM(payload_bytes) FROM session_facts),0)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let session: (i64, i64) = fixture
        .connection
        .query_row(
            "SELECT item_bytes,payload_bytes FROM acp_session_usage",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let global: (i64, i64) = fixture
        .connection
        .query_row(
            "SELECT item_bytes,shared_payload_bytes FROM acp_store_usage",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let project: i64 = fixture
        .connection
        .query_row("SELECT payload_bytes FROM acp_project_usage", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(session, (expected.0, expected.0 + expected.1));
    assert_eq!(global, session);
    assert_eq!(project, session.1);
}
