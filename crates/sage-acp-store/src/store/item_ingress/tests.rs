use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload, lifecycle::ItemLifecycle};

use super::{EncodedItemPayload, apply_item_ingress, encode_count};
use crate::store::{StoreError, test_fixtures};

fn text(body: &str) -> NormalizedPayload {
    NormalizedPayload::Text {
        text: SafeText::new("text", body).unwrap(),
        phase: None,
    }
}

fn stored_json(connection: &rusqlite::Connection, external: &str) -> (String, String, i64) {
    connection
        .query_row(
            "SELECT payload_json,payload_digest,payload_bytes FROM items WHERE external_item_id=?1",
            [external],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

#[test]
fn pre_encoded_item_ingress_stores_the_runtime_bytes_without_reencoding() {
    let mut fixture = test_fixtures::fixture();
    let payload = text("streamed once");
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let mut command = test_fixtures::item(&fixture.owner, "encoded-item");
    command.lifecycle = ItemLifecycle::Streaming;
    command.payload = payload;
    command.payload_digest = encoded.digest().to_owned();
    command.encoded_payload = Some(encoded.clone());

    let before = encode_count();
    apply_item_ingress(&mut fixture.connection, command.clone()).unwrap();
    assert_eq!(encode_count(), before);
    assert_eq!(
        stored_json(&fixture.connection, "encoded-item"),
        (
            encoded.json().to_owned(),
            encoded.digest().to_owned(),
            encoded.len() as i64
        )
    );

    let next = text("streamed once, then grew");
    let next_json = serde_json::to_string(&next).unwrap();
    command.payload = next;
    command.payload_digest = crate::store::facts::hex_digest(next_json.as_bytes());
    command.encoded_payload = None;
    command.now_millis += 1;
    let before = encode_count();
    apply_item_ingress(&mut fixture.connection, command).unwrap();
    assert_eq!(encode_count(), before + 1);
    assert_eq!(
        stored_json(&fixture.connection, "encoded-item").0,
        next_json
    );
}

#[test]
fn pre_encoded_item_ingress_rejects_a_digest_that_does_not_match_its_bytes() {
    let mut fixture = test_fixtures::fixture();
    let encoded = EncodedItemPayload::encode(&text("original")).unwrap();
    let mut command = test_fixtures::item(&fixture.owner, "tampered-item");
    command.payload = text("original");
    command.payload_digest = "0".repeat(64);
    command.encoded_payload = Some(encoded);
    let before = encode_count();
    assert!(matches!(
        apply_item_ingress(&mut fixture.connection, command),
        Err(StoreError::Corrupt("normalized item digest"))
    ));
    assert_eq!(encode_count(), before);
    let rows: i64 = fixture
        .connection
        .query_row(
            "SELECT COUNT(*) FROM items WHERE external_item_id='tampered-item'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn encoded_item_payload_matches_serde_json_and_enforces_the_item_cap() {
    let payload = text("parity");
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let json = serde_json::to_string(&payload).unwrap();
    assert_eq!(encoded.json(), json);
    assert_eq!(
        encoded.digest(),
        crate::store::facts::hex_digest(json.as_bytes())
    );
    let oversized = NormalizedPayload::Text {
        text: SafeText::new(
            "text",
            "x".repeat(sage_core::limits::LIMITS.wire.normalized_item_bytes as usize),
        )
        .unwrap(),
        phase: None,
    };
    assert!(matches!(
        EncodedItemPayload::encode(&oversized),
        Err(StoreError::PayloadTooLarge)
    ));
}
