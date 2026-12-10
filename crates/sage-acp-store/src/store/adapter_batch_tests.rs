use super::{
    extended_tests::*,
    test_fixtures::{Fixture, batch, chat, fixture, item, migrated_fixture, project},
    *,
};
use sage_acp_core::ActivityRole;

use crate::projection::ItemContent;
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, RequiredText, SafeText, SchemaVersionV1,
    },
    intent::{
        ActivityProvenanceV1, ActivitySourceKind, ExternalId, NormalizedPayload, ToolCategory,
    },
    lifecycle::{ActivityLifecycle, ItemLifecycle, TurnState},
    permissions::PermissionIntent,
};
use sage_core::limits::LIMITS;

mod child_settle_tests;
mod child_thread_tests;
mod command_turn_tests;
mod harness_title_tests;
mod lifecycle_tests;
mod mcp_progress_tests;
mod notice_failure_tests;
mod session_surface_tests;
mod settlement_tests;
mod snapshot_tests;
mod title_attempt_tests;
mod turn_activity_tests;

#[test]
fn event_n_failure_rolls_back_the_complete_adapter_batch() {
    let mut fixture = fixture();
    let before = projection(&fixture.connection);
    let command = batch(
        &fixture.owner,
        vec![
            AdapterInboundEvent::Item(item(&fixture.owner, "item-one")),
            AdapterInboundEvent::Turn {
                native_turn_id: None,
                state: TurnState::WaitingModel,
                now_millis: 7,
            },
        ],
    );
    assert!(matches!(
        apply_adapter_inbound_batch(&mut fixture.connection, command),
        Err(StoreError::InvalidTransition {
            resource: "adapterTurnState"
        })
    ));
    let count: i64 = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE external_item_id='item-one'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!((count, projection(&fixture.connection)), (0, before));
}

#[test]
fn activity_and_child_item_commit_or_rollback_as_one_adapter_batch() {
    let mut committed = fixture();
    apply_adapter_inbound_batch(
        &mut committed.connection,
        batch(
            &committed.owner,
            vec![AdapterInboundEvent::Item(item(&committed.owner, "parent"))],
        ),
    )
    .unwrap();
    apply_adapter_inbound_batch(
        &mut committed.connection,
        batch(
            &committed.owner,
            vec![activity_item(
                &committed.owner,
                "activity-one",
                "child-one",
                true,
            )],
        ),
    )
    .unwrap();
    let linked: (String, String, String) = committed
        .connection
        .query_row(
            "SELECT i.origin,i.activity_id,a.external_activity_id
             FROM items i JOIN session_activities a ON a.id=i.activity_id
             WHERE i.external_item_id='child-one'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(linked.0, "harnessActivity");
    assert!(!linked.1.is_empty());
    assert_eq!(linked.2, "activity-one");

    let mut rolled_back = fixture();
    apply_adapter_inbound_batch(
        &mut rolled_back.connection,
        batch(
            &rolled_back.owner,
            vec![AdapterInboundEvent::Item(item(
                &rolled_back.owner,
                "parent",
            ))],
        ),
    )
    .unwrap();
    assert!(matches!(
        apply_adapter_inbound_batch(
            &mut rolled_back.connection,
            batch(
                &rolled_back.owner,
                vec![activity_item(
                    &rolled_back.owner,
                    "activity-one",
                    "child-one",
                    false,
                )]
            )
        ),
        Err(StoreError::Corrupt("normalized item digest"))
    ));
    let retained: (i64, i64) = rolled_back
        .connection
        .query_row(
            "SELECT
               (SELECT COUNT(*) FROM session_activities),
               (SELECT COUNT(*) FROM items WHERE external_item_id='child-one')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(retained, (0, 0));
}

#[test]
fn limit_plus_one_and_foreign_ownership_fail_before_mutation() {
    let mut fixture = fixture();
    let before = projection(&fixture.connection);
    let events = (0..=LIMITS.queues.journal_facts_per_transaction)
        .map(|_| AdapterInboundEvent::Turn {
            native_turn_id: None,
            state: TurnState::Running,
            now_millis: 6,
        })
        .collect();
    assert!(matches!(
        AdapterInboundBatchCommand::new(fixture.owner.clone(), 1024, 4096, events),
        Err(StoreError::BatchShape)
    ));
    let mut foreign = fixture.owner.clone();
    foreign.external_session_id = ExternalId::new("external", "foreign").unwrap();
    assert!(matches!(
        apply_adapter_inbound_batch(
            &mut fixture.connection,
            batch(
                &foreign,
                vec![AdapterInboundEvent::Turn {
                    native_turn_id: None,
                    state: TurnState::Running,
                    now_millis: 6
                }]
            )
        ),
        Err(StoreError::Conflict {
            resource: "adapterBatchOwner"
        })
    ));
    assert_eq!(projection(&fixture.connection), before);
}

#[test]
fn durable_turn_item_limit_accepts_exact_and_rejects_plus_one_atomically() {
    let mut fixture = fixture();
    let additional = LIMITS.wire.items_per_turn - 1;
    let mut next = 0_u64;
    while next < additional {
        let take = (additional - next).min(LIMITS.queues.journal_facts_per_transaction);
        let events = (next..next + take)
            .map(|index| AdapterInboundEvent::Item(item(&fixture.owner, &format!("item-{index}"))))
            .collect();
        apply_adapter_inbound_batch(&mut fixture.connection, batch(&fixture.owner, events))
            .unwrap();
        next += take;
    }

    let exact: i64 = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exact, LIMITS.wire.items_per_turn as i64);

    let degraded = apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(
            &fixture.owner,
            vec![AdapterInboundEvent::Item(item(&fixture.owner, "item-over"))],
        ),
    )
    .unwrap();
    assert_eq!(degraded.disposition, MutationDisposition::Applied);
    let retention_fact: String = fixture
        .connection
        .query_row(
            "SELECT payload_json FROM session_facts
             WHERE session_id=?1 AND turn_id=?2 AND kind='turnRetentionLimited'",
            [
                fixture.owner.session_id.as_str(),
                fixture.owner.turn_id.as_str(),
            ],
            |row| row.get(0),
        )
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&retention_fact).unwrap();
    assert_eq!(parsed["resource"], "turnItems");
    assert_eq!(parsed["limit"], LIMITS.wire.items_per_turn);
    assert_eq!(parsed["droppedItems"], 1);
    let retained: i64 = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, exact);
}

#[test]
fn durable_turn_item_bytes_accept_exact_and_reject_the_next_item_atomically() {
    let mut fixture = fixture();
    let existing: i64 = fixture
        .connection
        .query_row(
            "SELECT COALESCE(SUM(payload_bytes),0) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let maximum = LIMITS.wire.normalized_item_bytes as usize;
    let mut remaining = LIMITS.wire.item_bytes_per_turn as usize - existing as usize;
    let minimum = serialized_text_payload_bytes(0);
    let mut sizes = Vec::new();
    while remaining > maximum {
        sizes.push(maximum);
        remaining -= maximum;
    }
    if remaining < minimum {
        let previous = sizes.pop().expect("the aggregate limit spans many items");
        remaining += previous;
        sizes.push(remaining - minimum);
        sizes.push(minimum);
    } else {
        sizes.push(remaining);
    }

    for (index, bytes) in sizes.into_iter().enumerate() {
        apply_item_ingress(
            &mut fixture.connection,
            sized_item(&fixture.owner, &format!("bytes-{index}"), bytes),
        )
        .unwrap();
    }
    let exact: i64 = fixture
        .connection
        .query_row(
            "SELECT COALESCE(SUM(payload_bytes),0) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exact, LIMITS.wire.item_bytes_per_turn as i64);

    assert!(matches!(
        apply_item_ingress(
            &mut fixture.connection,
            sized_item(&fixture.owner, "bytes-over", minimum)
        ),
        Err(StoreError::Capacity {
            resource: "turnItemBytes",
            limit
        }) if limit == LIMITS.wire.item_bytes_per_turn
    ));
    let retained: i64 = fixture
        .connection
        .query_row(
            "SELECT COALESCE(SUM(payload_bytes),0) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, exact);
}

fn activity_item(
    owner: &AdapterStoreOwner,
    external_activity: &str,
    external_item: &str,
    valid_item_digest: bool,
) -> AdapterInboundEvent {
    let provenance = ActivityProvenanceV1 {
        schema_version: SchemaVersionV1,
        source_kind: ActivitySourceKind::Collaboration,
        external_kind: RequiredText::new("kind", "subagent").unwrap(),
        extension_schema_id: None,
        safe_label: Some(RequiredText::new("label", "Fixture child").unwrap()),
    };
    let provenance_json = serde_json::to_string(&provenance).unwrap();
    let mut child = item(owner, external_item);
    if !valid_item_digest {
        child.payload_digest = "0".repeat(64);
    }
    AdapterInboundEvent::ActivityItem(Box::new(super::AdapterActivityItemCommand {
        external_activity_id: ExternalId::new("activity", external_activity).unwrap(),
        activity_kind: RequiredText::new("activityKind", "subagent").unwrap(),
        parent_external_activity_id: None,
        parent_external_item_id: ExternalId::new("parentItem", "parent").unwrap(),
        role: ActivityRole::Child,
        activity_lifecycle: ActivityLifecycle::Observed,
        depth: 1,
        observed_sequence: 1,
        provenance,
        provenance_digest: facts::hex_digest(provenance_json.as_bytes()),
        item: child,
    }))
}

fn serialized_text_payload_bytes(text_bytes: usize) -> usize {
    serde_json::to_string(&NormalizedPayload::Text {
        text: SafeText::new("text", "x".repeat(text_bytes)).unwrap(),
    })
    .unwrap()
    .len()
}

fn sized_item(owner: &AdapterStoreOwner, external: &str, bytes: usize) -> ItemIngressCommand {
    let overhead = serialized_text_payload_bytes(0);
    assert!(bytes >= overhead);
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", "x".repeat(bytes - overhead)).unwrap(),
    };
    let json = serde_json::to_string(&payload).unwrap();
    assert_eq!(json.len(), bytes);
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

fn terminal_item(
    owner: &AdapterStoreOwner,
    external: &str,
    payload: NormalizedPayload,
    lifecycle: ItemLifecycle,
) -> AdapterInboundEvent {
    let json = serde_json::to_string(&payload).unwrap();
    AdapterInboundEvent::Item(ItemIngressCommand {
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
        lifecycle,
        tool_state: None,
        now_millis: 7,
    })
}

fn permission(owner: &AdapterStoreOwner) -> PermissionIntent {
    let payload = NormalizedPayload::PermissionRequest {
        user_input: None,
        category: ToolCategory::Execute,
        summary: SafeText::new("summary", "Run command?").unwrap(),
        always_allow_scopes: Default::default(),
        accepts_deny_reason: false,
        offered_option_kinds: None,
        reason: None,
    };
    let json = serde_json::to_string(&payload).unwrap();
    PermissionIntent {
        request_id: SageServerRequestId::parse("request-adapter").unwrap(),
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: owner.turn_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        binding_digest: owner.binding_digest.clone(),
        external_request_id: ExternalId::new("external", "permission-adapter").unwrap(),
        kind: RequiredText::new("kind", "permission").unwrap(),
        payload_digest: "f".repeat(64),
        normalized_payload_digest: facts::hex_digest(json.as_bytes()),
        normalized_payload_json: json,
    }
}

fn projection(connection: &rusqlite::Connection) -> ProjectionRevision {
    let revision: i64 = connection
        .query_row(
            "SELECT projection_revision FROM chats WHERE id='chat-one'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    ProjectionRevision::new(revision as u64).unwrap()
}
