use super::{
    AcpStore, AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, DatabaseAcpStore,
    EncodedItemPayload, ItemIngressCommand, MutationDisposition, StoreError, StoreMutation,
    StoreMutationResult,
    adapter_batch::apply_adapter_inbound_batch,
    load_chat_page,
    test_fixtures::{assert_reconciled, batch, chat, item, migrated_fixture, project},
    wrap_in_memory,
};
use sage_acp_protocol::{
    contract::{SafeText, SageTurnId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_core::limits::LIMITS;

fn sized_item(
    owner: &AdapterStoreOwner,
    external: &str,
    text: String,
    lifecycle: ItemLifecycle,
    now_millis: i64,
) -> ItemIngressCommand {
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", text).unwrap(),
    };
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let digest = encoded.digest().to_owned();
    ItemIngressCommand {
        encoded_payload: Some(encoded),
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: owner.turn_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        external_item_id: ExternalId::new("external", external).unwrap(),
        activity_id: None,
        payload,
        payload_digest: digest,
        lifecycle,
        tool_state: None,
        now_millis,
    }
}

#[test]
fn turn_item_2049_degrades_via_savepoint_and_commits_terminal_turn() {
    let mut fixture = migrated_fixture();
    let existing: usize = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .unwrap() as usize;
    let cap = LIMITS.wire.items_per_turn as usize;
    let to_insert = cap.saturating_sub(existing);
    let chunk_size = LIMITS.queues.journal_facts_per_transaction as usize;
    let mut inserted = 0usize;
    while inserted < to_insert {
        let take = (to_insert - inserted).min(chunk_size);
        let events: Vec<_> = (inserted..inserted + take)
            .map(|idx| AdapterInboundEvent::Item(item(&fixture.owner, &format!("item-{idx}"))))
            .collect();
        apply_adapter_inbound_batch(&mut fixture.connection, batch(&fixture.owner, events))
            .unwrap();
        inserted += take;
    }

    let overflow_batch = batch(
        &fixture.owner,
        vec![
            AdapterInboundEvent::Item(item(&fixture.owner, "item-2049")),
            AdapterInboundEvent::Item(item(&fixture.owner, "item-2050")),
            AdapterInboundEvent::Turn {
                native_turn_id: None,
                state: TurnState::Completed,
                now_millis: 50,
            },
        ],
    );
    let mutation = apply_adapter_inbound_batch(&mut fixture.connection, overflow_batch).unwrap();
    assert_eq!(mutation.turn_cursor().state(), TurnState::Completed);
    assert_eq!(mutation.disposition, MutationDisposition::Applied);

    let item_count: i64 = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE turn_id=?1",
            [fixture.owner.turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(item_count, cap as i64);

    let fact_json: String = fixture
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
    let parsed: serde_json::Value = serde_json::from_str(&fact_json).unwrap();
    assert_eq!(parsed["resource"], "turnItems");
    assert_eq!(parsed["limit"], LIMITS.wire.items_per_turn);
    assert_eq!(parsed["droppedItems"], 2);

    assert_reconciled(&fixture);

    let page = load_chat_page(&fixture.connection, project(), chat(), None).unwrap();
    assert_eq!(page.turns.as_slice().len(), 1);
    assert_eq!(page.turns.as_slice()[0].state, TurnState::Completed);
}

#[test]
fn turn_item_bytes_overflow_mid_stream_degrades_and_commits_terminal() {
    let mut fixture = migrated_fixture();
    let per_item = 200_000usize;
    let body = "a".repeat(per_item);
    let count = (LIMITS.wire.item_bytes_per_turn as usize) / (per_item + 64);
    for idx in 0..count {
        let cmd = sized_item(
            &fixture.owner,
            &format!("big-{idx}"),
            body.clone(),
            ItemLifecycle::Completed,
            10 + idx as i64,
        );
        apply_adapter_inbound_batch(
            &mut fixture.connection,
            batch(&fixture.owner, vec![AdapterInboundEvent::Item(cmd)]),
        )
        .unwrap();
    }

    let overflow_item = sized_item(
        &fixture.owner,
        "big-overflow",
        body,
        ItemLifecycle::Streaming,
        100,
    );
    let mutation = apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(
            &fixture.owner,
            vec![
                AdapterInboundEvent::Item(overflow_item),
                AdapterInboundEvent::Turn {
                    native_turn_id: None,
                    state: TurnState::Completed,
                    now_millis: 101,
                },
            ],
        ),
    )
    .unwrap();
    assert_eq!(mutation.turn_cursor().state(), TurnState::Completed);

    let fact_json: String = fixture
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
    let parsed: serde_json::Value = serde_json::from_str(&fact_json).unwrap();
    assert_eq!(parsed["resource"], "turnItemBytes");
    assert_eq!(parsed["limit"], LIMITS.wire.item_bytes_per_turn);
    assert_eq!(parsed["droppedItems"], 1);
    assert_reconciled(&fixture);
}

#[test]
fn group_commit_isolates_bad_batch_and_preserves_valid_sibling() {
    let fixture = migrated_fixture();
    let valid_owner = fixture.owner.clone();
    let mut bad_owner = fixture.owner.clone();
    bad_owner.turn_id = SageTurnId::parse("missing-turn").unwrap();

    let valid_cmd = AdapterInboundBatchCommand::new(
        valid_owner.clone(),
        128,
        128,
        vec![AdapterInboundEvent::Item(item(&valid_owner, "good-item"))],
    )
    .unwrap();
    let bad_cmd = AdapterInboundBatchCommand::new(
        bad_owner.clone(),
        128,
        128,
        vec![AdapterInboundEvent::Item(item(&bad_owner, "bad-item"))],
    )
    .unwrap();

    let mut store = DatabaseAcpStore::new(wrap_in_memory(fixture.connection));
    let batch_good = [StoreMutation::AdapterInboundBatch(valid_cmd)];
    let batch_bad = [StoreMutation::AdapterInboundBatch(bad_cmd)];
    let outcomes = store.commit_group(&[&batch_good[..], &batch_bad[..]]);
    assert_eq!(outcomes.len(), 2);
    assert!(matches!(
        &outcomes[0],
        Ok(commit) if matches!(
            commit.results.as_slice(),
            [StoreMutationResult::AdapterBatch(m)] if m.disposition == MutationDisposition::Applied
        )
    ));
    assert!(matches!(
        &outcomes[1],
        Err(StoreError::Conflict {
            resource: "adapterBatchOwner"
        })
    ));
}
