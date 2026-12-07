use super::{ErrorKind, MAX_PLAN_ENTRIES, NormalizedPayload};

#[test]
fn durable_error_rows_decode_future_kinds_as_none() {
    for (kind, expected) in [
        (Some("attempt"), Some(ErrorKind::Attempt)),
        (Some("notice"), Some(ErrorKind::Notice)),
        (Some("futureErrorKind"), None),
        (Some(""), None),
        (None, None),
    ] {
        let mut row = serde_json::json!({
            "kind": "error",
            "payload": {"code": "retry", "message": "safe diagnostic", "retryable": true}
        });
        row["payload"]["kind"] = serde_json::json!(kind);
        let decoded: NormalizedPayload = serde_json::from_value(row).expect("durable error row");
        assert!(matches!(&decoded, NormalizedPayload::Error { kind, .. } if *kind == expected));
        let encoded = serde_json::to_value(decoded).expect("encode durable error row");
        assert_eq!(
            encoded["payload"].get("kind"),
            expected
                .and(kind)
                .map(|kind| serde_json::json!(kind))
                .as_ref()
        );
    }
    let legacy: NormalizedPayload = serde_json::from_str(
        r#"{"kind":"error","payload":{"code":"retry","message":"safe diagnostic","retryable":true}}"#,
    ).expect("legacy row without kind");
    assert!(matches!(
        legacy,
        NormalizedPayload::Error { kind: None, .. }
    ));
}

#[test]
fn an_old_snapshot_decodes_without_a_refusal_reason_and_the_flag_round_trips() {
    use super::CapabilitySnapshotV1;
    let old = serde_json::json!({
        "schemaVersion": 1, "protocolVersion": "1", "newSession": true,
        "resumeSession": true, "loadSession": false, "closeSession": false,
        "prompt": true, "cancel": true, "activeTurnSteer": false,
        "childConversationProjection": false, "childTranscriptRead": false,
        "collaborationEventProjection": false, "multiRootExtensionSchemaId": null,
        "modelCount": 0, "configCount": 0
    });
    let mut snapshot: CapabilitySnapshotV1 =
        serde_json::from_value(old).expect("pre-reason snapshot");
    assert!(!snapshot.permission_reject_reason);
    assert!(
        serde_json::to_value(&snapshot)
            .unwrap()
            .get("permissionRejectReason")
            .is_none()
    );
    snapshot.permission_reject_reason = true;
    let encoded = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(encoded["permissionRejectReason"], true);
    let decoded: CapabilitySnapshotV1 = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, snapshot);
}

#[test]
fn always_allow_scopes_round_trip_and_stay_bounded() {
    let legacy: NormalizedPayload = serde_json::from_value(serde_json::json!({
        "kind": "permissionRequest",
        "payload": {"category": "execute", "summary": "Run a command",
            "offeredOptionKinds": ["allow_once", "allow_always", "reject_once"]}
    }))
    .expect("row stored before scopes");
    let NormalizedPayload::PermissionRequest {
        always_allow_scopes,
        accepts_deny_reason,
        ..
    } = &legacy
    else {
        panic!("permission row");
    };
    assert!(always_allow_scopes.is_empty());
    assert!(!accepts_deny_reason);
    assert!(
        serde_json::to_value(&legacy).unwrap()["payload"]
            .get("alwaysAllowScopes")
            .is_none()
    );
    let scope = |id: &str| serde_json::json!({"id": id, "label": "Yes, and don't ask again"});
    let mut row = serde_json::json!({
        "kind": "permissionRequest",
        "payload": {"category": "execute", "summary": "Run a command",
            "offeredOptionKinds": ["allow_always"],
            "alwaysAllowScopes": [scope("session"), scope("localSettings")],
            "acceptsDenyReason": true}
    });
    let scoped: NormalizedPayload = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(serde_json::to_value(&scoped).unwrap(), row);
    row["payload"]["alwaysAllowScopes"] =
        serde_json::json!([scope("a"), scope("b"), scope("c"), scope("d"), scope("e")]);
    assert!(serde_json::from_value::<NormalizedPayload>(row.clone()).is_err());
    row["payload"]["alwaysAllowScopes"] =
        serde_json::json!([{"id": "a", "label": "x".repeat(129)}]);
    assert!(serde_json::from_value::<NormalizedPayload>(row).is_err());
}

#[test]
fn the_desktop_plan_entry_cap_matches_the_native_bound() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/services/acpDesktopResponseItems.ts"
    ))
    .expect("read desktop response items");
    let declared = source
        .lines()
        .find_map(|line| line.trim().strip_prefix("const MAX_PLAN_ENTRIES = "))
        .and_then(|rest| rest.strip_suffix(';'))
        .expect("desktop MAX_PLAN_ENTRIES declaration");
    assert_eq!(declared.parse::<usize>(), Ok(MAX_PLAN_ENTRIES));
}
