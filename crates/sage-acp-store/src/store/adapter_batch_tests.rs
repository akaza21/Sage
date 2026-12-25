use super::{
    test_fixtures::{Fixture, batch, chat, fixture, item, project, text},
    *,
};
use crate::projection::{AcpChatPage, ItemContent};
use sage_acp_core::ActivityRole;
use sage_acp_protocol::{
    contract::{ClientIntentId, EntityRevision, RequiredText, SafeText, SchemaVersionV1},
    intent::{ActivityProvenanceV1, ActivitySourceKind, ExternalId, NormalizedPayload},
    lifecycle::{ActivityLifecycle, DeliveryState, ItemLifecycle, TurnState},
    scheduler::RuntimeOwner,
};
use sage_core::limits::LIMITS;

fn completed(owner: &AdapterStoreOwner, external: &str) -> AdapterInboundEvent {
    let payload = text("adapter text");
    AdapterInboundEvent::Item(item(owner, external, payload, ItemLifecycle::Completed))
}

fn turn(state: TurnState) -> AdapterInboundEvent {
    AdapterInboundEvent::Turn {
        native_turn_id: None,
        state,
        now_millis: 6,
    }
}

fn apply(
    fixture: &mut Fixture,
    events: Vec<AdapterInboundEvent>,
) -> Result<AdapterBatchMutation, StoreError> {
    apply_adapter_inbound_batch(&mut fixture.connection, batch(&fixture.owner, events))
}

fn page(fixture: &Fixture) -> AcpChatPage {
    load_chat_page(&fixture.connection, project(), chat(), None).unwrap()
}

fn stored(fixture: &Fixture, sql: &str) -> String {
    fixture
        .connection
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_activity_and_its_item_commit_or_roll_back_as_one_batch() {
    let provenance = ActivityProvenanceV1 {
        schema_version: SchemaVersionV1,
        source_kind: ActivitySourceKind::Collaboration,
        external_kind: RequiredText::new("kind", "subagent").unwrap(),
        extension_schema_id: None,
        safe_label: None,
    };
    let provenance_json = serde_json::to_string(&provenance).unwrap();
    let mut fixture = fixture();
    let parent = completed(&fixture.owner, "parent");
    apply(&mut fixture, vec![parent]).unwrap();
    let mut command = AdapterActivityItemCommand {
        external_activity_id: ExternalId::new("activity", "activity-one").unwrap(),
        activity_kind: RequiredText::new("activityKind", "subagent").unwrap(),
        parent_external_activity_id: None,
        parent_external_item_id: ExternalId::new("parentItem", "parent").unwrap(),
        role: ActivityRole::Child,
        activity_lifecycle: ActivityLifecycle::Observed,
        depth: 1,
        observed_sequence: 1,
        provenance,
        provenance_digest: hex_digest(provenance_json.as_bytes()),
        item: item(
            &fixture.owner,
            "child",
            text("child"),
            ItemLifecycle::Completed,
        ),
    };
    let valid = AdapterInboundEvent::ActivityItem(Box::new(command.clone()));
    command.item.payload_digest = "0".repeat(64);
    let tampered = AdapterInboundEvent::ActivityItem(Box::new(command));
    let rows = "SELECT concat_ws(' ',(SELECT COUNT(*) FROM session_activities),
                (SELECT COUNT(*) FROM items),projection_revision) FROM chats";
    let before = stored(&fixture, rows);
    assert!(matches!(
        apply(&mut fixture, vec![tampered]),
        Err(StoreError::Corrupt("normalized item digest"))
    ));
    assert_eq!(stored(&fixture, rows), before);
    apply(&mut fixture, vec![valid]).unwrap();
    let linked = stored(
        &fixture,
        "SELECT i.origin||' '||a.external_activity_id FROM items i
         JOIN session_activities a ON a.id=i.activity_id WHERE i.external_item_id='child'",
    );
    assert_eq!(linked, "harnessActivity activity-one");
}

#[test]
fn an_oversized_or_foreign_batch_is_refused() {
    let mut fixture = fixture();
    let oversized = (0..=LIMITS.queues.journal_facts_per_transaction)
        .map(|_| turn(TurnState::Running))
        .collect();
    assert!(matches!(
        AdapterInboundBatchCommand::new(fixture.owner.clone(), 1024, 4096, oversized),
        Err(StoreError::BatchShape)
    ));
    fixture.owner.external_session_id = ExternalId::new("external", "foreign").unwrap();
    assert!(matches!(
        apply(&mut fixture, vec![turn(TurnState::Running)]),
        Err(StoreError::Conflict("adapterBatchOwner"))
    ));
}

#[test]
fn a_turn_over_its_item_limit_drops_the_item_and_records_it() {
    let mut fixture = fixture();
    let limit = LIMITS.wire.items_per_turn;
    for index in 1..=limit {
        let event = completed(&fixture.owner, &format!("item-{index}"));
        let applied = apply(&mut fixture, vec![event]).unwrap();
        assert_eq!(applied.disposition, MutationDisposition::Applied);
    }
    let retained = stored(&fixture, "SELECT CAST(COUNT(*) AS TEXT) FROM items");
    assert_eq!(retained, limit.to_string());
    let fact = stored(
        &fixture,
        "SELECT payload_json FROM session_facts WHERE kind='turnRetentionLimited'",
    );
    let fact: serde_json::Value = serde_json::from_str(&fact).unwrap();
    assert_eq!(
        (&fact["resource"], &fact["limit"], &fact["droppedItems"]),
        (&"turnItems".into(), &limit.into(), &1.into())
    );
}

#[test]
fn a_turn_over_its_byte_limit_refuses_the_item() {
    let mut fixture = fixture();
    let body = "x".repeat(LIMITS.wire.normalized_item_bytes as usize - 100);
    let items_that_fit = LIMITS.wire.item_bytes_per_turn / LIMITS.wire.normalized_item_bytes;
    for index in 0..=items_that_fit {
        let command = item(
            &fixture.owner,
            &format!("item-{index}"),
            text(body.clone()),
            ItemLifecycle::Completed,
        );
        let result = apply_item_ingress(&mut fixture.connection, command);
        assert_eq!(result.is_ok(), index < items_that_fit, "item {index}");
        if index == items_that_fit {
            assert!(matches!(
                result,
                Err(StoreError::Capacity {
                    resource: "turnItemBytes",
                    ..
                })
            ));
        }
    }
}

#[test]
fn the_harness_turn_state_correlates_the_send_and_its_first_terminal_wins() {
    let mut fixture = fixture();
    let running = vec![turn(TurnState::Running), turn(TurnState::WaitingModel)];
    let waiting = apply(&mut fixture, running).unwrap();
    let cursor = waiting.turn_cursor();
    assert_eq!(
        (cursor.state(), cursor.delivery_state()),
        (TurnState::WaitingModel, DeliveryState::Correlated)
    );
    assert_eq!(cursor.projection_revision(), waiting.projection_revision);
    assert_eq!(
        stored(&fixture, "SELECT state||' '||delivery_state FROM turns"),
        "waitingModel correlated"
    );
    let first = apply(&mut fixture, vec![turn(TurnState::Completed)]).unwrap();
    let replay = apply(&mut fixture, vec![turn(TurnState::Completed)]).unwrap();
    assert_eq!(replay.disposition, MutationDisposition::Duplicate);
    assert_eq!(replay.turn_cursor(), first.turn_cursor());
    assert!(matches!(
        apply(&mut fixture, vec![turn(TurnState::Failed)]),
        Err(StoreError::TerminalConflict("turn"))
    ));
    assert_eq!(stored(&fixture, "SELECT state FROM turns"), "completed");
}

#[test]
fn items_reload_losslessly_and_an_identical_batch_is_a_no_op() {
    let mut fixture = fixture();
    let error = NormalizedPayload::Error {
        kind: None,
        code: SafeText::new("code", "providerError").unwrap(),
        message: SafeText::new("message", "safe message").unwrap(),
        retryable: true,
        reason: None,
    };
    let unsupported = NormalizedPayload::Unsupported {
        external_kind: SafeText::new("kind", "futureEvent").unwrap(),
        summary: SafeText::new("summary", "Unsupported event").unwrap(),
    };
    let owner = &fixture.owner;
    let events = vec![
        AdapterInboundEvent::Item(item(owner, "error", error, ItemLifecycle::Failed)),
        AdapterInboundEvent::Item(item(
            owner,
            "unsupported",
            unsupported,
            ItemLifecycle::Unsupported,
        )),
    ];
    let first = apply(&mut fixture, events.clone()).unwrap();
    let second = apply(&mut fixture, events).unwrap();
    assert_eq!(second.disposition, MutationDisposition::Duplicate);
    assert_eq!(first.projection_revision, second.projection_revision);
    let page = page(&fixture);
    let items = page.turns.as_slice()[0].items.as_slice();
    assert!(matches!(
        &items[1].content,
        ItemContent::Error { code, .. } if code.as_str() == "providerError"
    ));
    assert!(matches!(
        &items[2].content,
        ItemContent::Unsupported { category, .. } if category.as_str() == "futureEvent"
    ));
}

#[test]
fn the_latest_usage_snapshot_replaces_the_last_even_after_the_turn_ended() {
    let mut fixture = fixture();
    let usage = |input_tokens, output_tokens, context_window| {
        AdapterInboundEvent::UsageSnapshot(TurnUsageSnapshotCommand {
            input_tokens,
            output_tokens,
            context_window,
            now_millis: 8,
        })
    };
    let first = apply(
        &mut fixture,
        vec![turn(TurnState::Running), usage(10, 4, Some(272_000))],
    )
    .unwrap();
    apply(&mut fixture, vec![turn(TurnState::Completed)]).unwrap();
    let replaced = apply(&mut fixture, vec![usage(30, 6, None)]).unwrap();
    assert_eq!(replaced.disposition, MutationDisposition::Applied);
    assert_ne!(replaced.projection_revision, first.projection_revision);
    let page = page(&fixture);
    let turn = &page.turns.as_slice()[0];
    assert_eq!(turn.state, TurnState::Completed);
    assert_eq!(turn.items.as_slice().len(), 1);
    let usage = turn.usage.as_ref().unwrap();
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.context_window
        ),
        (30, 6, None)
    );
}

#[test]
fn a_cancelled_turn_names_the_user_only_when_the_user_cancelled() {
    for (user_cancelled, events, state, reason) in [
        (
            true,
            vec![TurnState::Running, TurnState::Interrupted],
            "interrupted",
            "cancelledByUser",
        ),
        (
            true,
            vec![TurnState::Cancelled],
            "cancelled",
            "cancelledByUser",
        ),
        (false, vec![TurnState::Cancelled], "cancelled", "none"),
    ] {
        let mut fixture = fixture();
        if user_cancelled {
            let command = BeginCancelCommand {
                turn: TurnMutationCommand {
                    owner: RuntimeOwner {
                        project_id: project(),
                        chat_id: chat(),
                        session_id: fixture.owner.owner.session_id.clone(),
                        runtime_epoch: fixture.owner.owner.runtime_epoch,
                    },
                    turn_id: fixture.owner.turn_id.clone(),
                    expected_revision: EntityRevision::new(1).unwrap(),
                    now_millis: 6,
                },
                client_intent_id: ClientIntentId::parse("cancel").unwrap(),
            };
            begin_cancel(&mut fixture.connection, command).unwrap();
        }
        apply(&mut fixture, events.into_iter().map(turn).collect()).unwrap();
        let ended = stored(
            &fixture,
            "SELECT t.state||' '||COALESCE(r.kind,'none') FROM turns t
             LEFT JOIN acp_turn_terminal_reasons r ON r.turn_id=t.id",
        );
        assert_eq!(ended, format!("{state} {reason}"));
    }
}
