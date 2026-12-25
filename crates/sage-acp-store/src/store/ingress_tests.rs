use super::{
    test_fixtures::{fixture, item, text},
    *,
};
use sage_acp_core::ActivityRole;
use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::{ActivityProvenanceV1, ActivitySourceKind, ExternalId},
    lifecycle::{ActivityLifecycle, ItemLifecycle},
};
use sage_core::limits::LIMITS;

#[test]
fn replayed_items_and_activities_are_no_ops_and_the_first_terminal_state_wins() {
    use MutationDisposition::{Applied, Duplicate};

    let mut fixture = fixture();
    let connection = &mut fixture.connection;
    let owner = &fixture.owner;
    let started = apply_item_ingress(
        connection,
        item(owner, "item", text("hello"), ItemLifecycle::Started),
    )
    .unwrap();
    for (lifecycle, expected) in [
        (ItemLifecycle::Started, Duplicate),
        (ItemLifecycle::Completed, Applied),
        (ItemLifecycle::Failed, Duplicate),
    ] {
        let replay = apply_item_ingress(connection, item(owner, "item", text("hello"), lifecycle));
        assert_eq!(
            replay.unwrap().entity.disposition,
            expected,
            "{lifecycle:?}"
        );
    }
    let stored: String = connection
        .query_row(
            "SELECT lifecycle FROM items WHERE external_item_id='item'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, "completed");

    let provenance = ActivityProvenanceV1 {
        schema_version: SchemaVersionV1,
        source_kind: ActivitySourceKind::Collaboration,
        external_kind: RequiredText::new("kind", "subagent").unwrap(),
        extension_schema_id: None,
        safe_label: None,
    };
    let provenance_json = serde_json::to_string(&provenance).unwrap();
    let activity = ActivityIngressCommand {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: owner.turn_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        external_activity_id: ExternalId::new("external", "activity").unwrap(),
        activity_kind: RequiredText::new("kind", "subagent").unwrap(),
        parent_activity_id: None,
        parent_item_id: started.item_id,
        role: ActivityRole::Child,
        lifecycle: ActivityLifecycle::Observed,
        depth: 1,
        observed_sequence: 1,
        provenance,
        provenance_digest: hex_digest(provenance_json.as_bytes()),
        now_millis: 6,
    };
    for expected in [Applied, Duplicate] {
        let observed = apply_activity_ingress(connection, activity.clone()).unwrap();
        assert_eq!(observed.entity.disposition, expected);
    }
}

#[test]
fn an_item_encoded_by_the_runtime_is_stored_as_it_is_or_refused() {
    let mut fixture = fixture();
    let payload = text("streamed once");
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let mut command = item(&fixture.owner, "item", payload, ItemLifecycle::Streaming);
    assert_eq!(encoded.digest(), command.payload_digest);
    command.encoded_payload = Some(encoded.clone());
    let mut tampered = command.clone();
    tampered.payload_digest = "0".repeat(64);
    assert!(matches!(
        apply_item_ingress(&mut fixture.connection, tampered),
        Err(StoreError::Corrupt("normalized item digest"))
    ));
    apply_item_ingress(&mut fixture.connection, command).unwrap();
    let stored: String = fixture
        .connection
        .query_row(
            "SELECT payload_json FROM items WHERE external_item_id='item'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, encoded.json());

    let escaped_past_the_limit = "\"".repeat(LIMITS.wire.normalized_item_bytes as usize / 2);
    assert!(matches!(
        EncodedItemPayload::encode(&text(escaped_past_the_limit)),
        Err(StoreError::PayloadTooLarge)
    ));
}
